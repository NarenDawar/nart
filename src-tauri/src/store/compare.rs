use super::{Store, now_ms};
use crate::error::{AppError, Result};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct CompareId(pub i64);

/// Which of the two answers. A and B carry no meaning of their own: the
/// caller decided which model sits on which side when the session was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    A,
    B,
}

/// The reader's choice once both answers are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    A,
    B,
    Tie,
    BothBad,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Verdict::A => "a",
            Verdict::B => "b",
            Verdict::Tie => "tie",
            Verdict::BothBad => "both_bad",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "a" => Ok(Verdict::A),
            "b" => Ok(Verdict::B),
            "tie" => Ok(Verdict::Tie),
            "both_bad" => Ok(Verdict::BothBad),
            other => Err(AppError::Data(format!("unknown verdict {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SideStatus {
    Pending,
    Running,
    Done,
    Failed,
}

impl SideStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SideStatus::Pending => "pending",
            SideStatus::Running => "running",
            SideStatus::Done => "done",
            SideStatus::Failed => "failed",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "pending" => Ok(SideStatus::Pending),
            "running" => Ok(SideStatus::Running),
            "done" => Ok(SideStatus::Done),
            "failed" => Ok(SideStatus::Failed),
            other => Err(AppError::Data(format!("unknown side status {other}"))),
        }
    }
}

/// One prompt answered by two models. The model names are a snapshot taken
/// when the session was made; the ids may point at models that are gone.
/// Serialized in camelCase, like every other type sent to the webview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: CompareId,
    pub prompt: String,
    pub model_a: i64,
    pub name_a: String,
    pub model_b: i64,
    pub name_b: String,
    pub answer_a: String,
    pub answer_b: String,
    pub status_a: SideStatus,
    pub status_b: SideStatus,
    pub created_at: i64,
    pub vote: Option<Verdict>,
    pub voted_at: Option<i64>,
}

const SELECT: &str = "SELECT s.id, s.prompt, s.model_a, s.name_a, s.model_b, s.name_b,
        s.answer_a, s.answer_b, s.status_a, s.status_b, s.created_at, v.verdict, v.voted_at
     FROM compare_sessions s LEFT JOIN compare_votes v ON v.session_id = s.id";

fn row_to_session(r: &Row<'_>) -> Result<Session> {
    let status_a: String = r.get(8)?;
    let status_b: String = r.get(9)?;
    let vote: Option<String> = r.get(11)?;
    Ok(Session {
        id: CompareId(r.get(0)?),
        prompt: r.get(1)?,
        model_a: r.get(2)?,
        name_a: r.get(3)?,
        model_b: r.get(4)?,
        name_b: r.get(5)?,
        answer_a: r.get(6)?,
        answer_b: r.get(7)?,
        status_a: SideStatus::parse(&status_a)?,
        status_b: SideStatus::parse(&status_b)?,
        created_at: r.get(10)?,
        vote: vote.as_deref().map(Verdict::parse).transpose()?,
        voted_at: r.get(12)?,
    })
}

/// Starts a session with both sides pending. The caller has already decided
/// which model is A and which is B.
pub fn create_session(
    store: &Store,
    prompt: &str,
    model_a: (i64, &str),
    model_b: (i64, &str),
) -> Result<CompareId> {
    let conn = store.conn();
    conn.execute(
        "INSERT INTO compare_sessions (prompt, model_a, name_a, model_b, name_b, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![prompt, model_a.0, model_a.1, model_b.0, model_b.1, now_ms()],
    )?;
    Ok(CompareId(conn.last_insert_rowid()))
}

pub fn get_session(store: &Store, id: CompareId) -> Result<Session> {
    let conn = store.conn();
    let sql = format!("{SELECT} WHERE s.id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![id.0])?;
    match rows.next()? {
        Some(row) => row_to_session(row),
        None => Err(AppError::NotFound),
    }
}

/// Every session, newest first.
pub fn list_sessions(store: &Store) -> Result<Vec<Session>> {
    let conn = store.conn();
    let sql = format!("{SELECT} ORDER BY s.created_at DESC, s.id DESC");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_session(row)?);
    }
    Ok(out)
}

/// `set_side` on a session that already has its vote.
pub const MSG_PICKED: &str =
    "You already picked for this comparison, so its answers cannot change.";

/// Sets one side's status and, when `answer` is given, replaces its text.
/// `None` leaves the text as it is. Refused (`MSG_PICKED`) once the session
/// has its vote, so the answers a vote was cast on never change.
pub fn set_side(
    store: &Store,
    id: CompareId,
    side: Side,
    status: SideStatus,
    answer: Option<&str>,
) -> Result<()> {
    let (status_col, answer_col) = match side {
        Side::A => ("status_a", "answer_a"),
        Side::B => ("status_b", "answer_b"),
    };
    let sql = format!(
        "UPDATE compare_sessions SET {status_col} = ?1, {answer_col} = COALESCE(?2, {answer_col})
         WHERE id = ?3 AND NOT EXISTS (SELECT 1 FROM compare_votes WHERE session_id = ?3)"
    );
    let conn = store.conn();
    let n = conn.execute(&sql, params![status.as_str(), answer, id.0])?;
    if n == 0 {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM compare_sessions WHERE id = ?1",
                params![id.0],
                |r| r.get(0),
            )
            .optional()?;
        return Err(match exists {
            Some(_) => AppError::Failed(MSG_PICKED.into()),
            None => AppError::NotFound,
        });
    }
    Ok(())
}

/// Records the one vote a session gets. Refused until both answers are in,
/// and refused if the session already has a vote.
pub fn cast_vote(store: &Store, id: CompareId, verdict: Verdict) -> Result<()> {
    let mut conn = store.conn();
    let tx = conn.transaction()?;
    let statuses: Option<(String, String)> = tx
        .query_row(
            "SELECT status_a, status_b FROM compare_sessions WHERE id = ?1",
            params![id.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((a, b)) = statuses else {
        return Err(AppError::NotFound);
    };
    if SideStatus::parse(&a)? != SideStatus::Done || SideStatus::parse(&b)? != SideStatus::Done {
        return Err(AppError::Failed(
            "Both answers need to be finished before you can pick one.".into(),
        ));
    }
    let n = tx.execute(
        "INSERT OR IGNORE INTO compare_votes (session_id, verdict, voted_at) VALUES (?1, ?2, ?3)",
        params![id.0, verdict.as_str(), now_ms()],
    )?;
    if n == 0 {
        return Err(AppError::Failed(
            "You already picked for this comparison. A pick cannot be changed.".into(),
        ));
    }
    tx.commit()?;
    Ok(())
}

/// Removes the session and its vote.
pub fn delete_session(store: &Store, id: CompareId) -> Result<()> {
    let n = store
        .conn()
        .execute("DELETE FROM compare_sessions WHERE id = ?1", params![id.0])?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::key::{KeySource, MemoryKeySource};
    use super::super::testutil::*;
    use super::super::{DB_FILE, Store};
    use super::*;
    use crate::error::AppError;
    use crate::store::models::{InstalledModel, register_installed};
    use rusqlite::Connection;
    use rusqlite_migration::{M, Migrations};
    use tempfile::tempdir;

    fn votes(s: &Store) -> i64 {
        s.conn()
            .query_row("SELECT count(*) FROM compare_votes", [], |r| r.get(0))
            .unwrap()
    }

    fn done_session(s: &Store) -> CompareId {
        let id = create_session(s, "Why is the sky blue?", (1, "Alpha"), (2, "Beta")).unwrap();
        set_side(s, id, Side::A, SideStatus::Done, Some("a text")).unwrap();
        set_side(s, id, Side::B, SideStatus::Done, Some("b text")).unwrap();
        id
    }

    #[test]
    fn create_and_read_back() {
        let (_d, _k, s) = fresh();
        let id = create_session(&s, "hello", (7, "Alpha"), (9, "Beta")).unwrap();
        let got = get_session(&s, id).unwrap();
        assert_eq!(got.id, id);
        assert_eq!(got.prompt, "hello");
        assert_eq!((got.model_a, got.name_a.as_str()), (7, "Alpha"));
        assert_eq!((got.model_b, got.name_b.as_str()), (9, "Beta"));
        assert_eq!((got.answer_a.as_str(), got.answer_b.as_str()), ("", ""));
        assert_eq!(got.status_a, SideStatus::Pending);
        assert_eq!(got.status_b, SideStatus::Pending);
        assert_eq!((got.vote, got.voted_at), (None, None));
        assert!(matches!(
            get_session(&s, CompareId(999)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn list_is_newest_first() {
        let (_d, _k, s) = fresh();
        let first = create_session(&s, "one", (1, "A"), (2, "B")).unwrap();
        let second = create_session(&s, "two", (1, "A"), (2, "B")).unwrap();
        let ids: Vec<CompareId> = list_sessions(&s)
            .unwrap()
            .into_iter()
            .map(|x| x.id)
            .collect();
        assert_eq!(ids, vec![second, first]);
    }

    #[test]
    fn set_side_keeps_text_when_answer_is_none() {
        let (_d, _k, s) = fresh();
        let id = create_session(&s, "p", (1, "A"), (2, "B")).unwrap();
        set_side(&s, id, Side::A, SideStatus::Running, Some("partial")).unwrap();
        set_side(&s, id, Side::A, SideStatus::Failed, None).unwrap();
        let got = get_session(&s, id).unwrap();
        assert_eq!(got.answer_a, "partial");
        assert_eq!(got.status_a, SideStatus::Failed);
        assert_eq!(got.status_b, SideStatus::Pending);
        assert!(matches!(
            set_side(&s, CompareId(999), Side::A, SideStatus::Done, None),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn set_side_is_refused_after_the_vote() {
        let (_d, _k, s) = fresh();
        let id = done_session(&s);
        cast_vote(&s, id, Verdict::A).unwrap();
        let err = set_side(&s, id, Side::B, SideStatus::Failed, Some("other")).unwrap_err();
        assert_eq!(err.to_string(), MSG_PICKED);
        let got = get_session(&s, id).unwrap();
        assert_eq!(
            (got.status_b, got.answer_b.as_str()),
            (SideStatus::Done, "b text")
        );
    }

    #[test]
    fn vote_is_stored_and_read_back() {
        let (_d, _k, s) = fresh();
        let id = done_session(&s);
        cast_vote(&s, id, Verdict::BothBad).unwrap();
        let got = get_session(&s, id).unwrap();
        assert_eq!(got.vote, Some(Verdict::BothBad));
        assert!(got.voted_at.is_some());
    }

    #[test]
    fn second_vote_is_refused() {
        let (_d, _k, s) = fresh();
        let id = done_session(&s);
        cast_vote(&s, id, Verdict::A).unwrap();
        assert!(cast_vote(&s, id, Verdict::A).is_err());
        assert!(cast_vote(&s, id, Verdict::B).is_err());
        assert_eq!(get_session(&s, id).unwrap().vote, Some(Verdict::A));
        assert_eq!(votes(&s), 1);
    }

    #[test]
    fn vote_refused_until_both_sides_done() {
        let (_d, _k, s) = fresh();
        let id = create_session(&s, "p", (1, "A"), (2, "B")).unwrap();
        set_side(&s, id, Side::A, SideStatus::Done, Some("a")).unwrap();
        for status in [SideStatus::Pending, SideStatus::Running, SideStatus::Failed] {
            set_side(&s, id, Side::B, status, None).unwrap();
            assert!(cast_vote(&s, id, Verdict::Tie).is_err());
            assert_eq!(votes(&s), 0);
            assert_eq!(get_session(&s, id).unwrap().vote, None);
        }
        set_side(&s, id, Side::B, SideStatus::Done, Some("b")).unwrap();
        cast_vote(&s, id, Verdict::Tie).unwrap();
    }

    #[test]
    fn vote_on_a_missing_session_is_not_found() {
        let (_d, _k, s) = fresh();
        assert!(matches!(
            cast_vote(&s, CompareId(5), Verdict::A),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn delete_removes_the_vote() {
        let (_d, _k, s) = fresh();
        let id = done_session(&s);
        cast_vote(&s, id, Verdict::B).unwrap();
        assert_eq!(votes(&s), 1);
        delete_session(&s, id).unwrap();
        assert!(matches!(get_session(&s, id), Err(AppError::NotFound)));
        assert_eq!(votes(&s), 0);
        assert!(matches!(delete_session(&s, id), Err(AppError::NotFound)));
    }

    #[test]
    fn restart_marks_running_sides_failed() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let (mid, both, done);
        {
            let s = open(d.path(), &k);
            mid = create_session(&s, "p", (1, "A"), (2, "B")).unwrap();
            set_side(&s, mid, Side::A, SideStatus::Running, Some("half an answ")).unwrap();
            // Side B stays Pending.
            both = create_session(&s, "q", (1, "A"), (2, "B")).unwrap();
            set_side(&s, both, Side::A, SideStatus::Done, Some("whole")).unwrap();
            set_side(&s, both, Side::B, SideStatus::Running, Some("part")).unwrap();
            done = done_session(&s);
        }
        let s = open(d.path(), &k);
        let m = get_session(&s, mid).unwrap();
        assert_eq!(
            (m.status_a, m.status_b),
            (SideStatus::Failed, SideStatus::Failed)
        );
        assert_eq!(m.answer_a, "half an answ");
        let b = get_session(&s, both).unwrap();
        assert_eq!(
            (b.status_a, b.status_b),
            (SideStatus::Done, SideStatus::Failed)
        );
        assert_eq!(
            (b.answer_a.as_str(), b.answer_b.as_str()),
            ("whole", "part")
        );
        let d = get_session(&s, done).unwrap();
        assert_eq!(
            (d.status_a, d.status_b),
            (SideStatus::Done, SideStatus::Done)
        );
    }

    #[test]
    fn deleting_a_model_keeps_its_comparisons() {
        let (_d, _k, s) = fresh();
        let model = register_installed(
            &s,
            InstalledModel {
                id: 0,
                source: "huggingface".into(),
                repo: "org/repo".into(),
                file: "m.gguf".into(),
                quant: None,
                size_bytes: 1,
                license: None,
                path: "models/m.gguf".into(),
                sha256: "ab".into(),
                installed_at: 0,
                last_used: None,
            },
        )
        .unwrap();
        let id = create_session(&s, "p", (model, "Mistral 7B"), (model + 1, "Qwen")).unwrap();
        s.conn()
            .execute("DELETE FROM models WHERE id = ?1", [model])
            .unwrap();
        let got = get_session(&s, id).unwrap();
        assert_eq!((got.model_a, got.name_a.as_str()), (model, "Mistral 7B"));
        assert_eq!(got.name_b, "Qwen");
        assert_eq!(list_sessions(&s).unwrap().len(), 1);
    }

    #[test]
    fn wire_names_match_the_brief() {
        fn j<T: serde::Serialize>(v: T) -> String {
            serde_json::to_string(&v).unwrap()
        }
        assert_eq!(j(Side::A), "\"a\"");
        assert_eq!(j(Verdict::BothBad), "\"both_bad\"");
        assert_eq!(j(Verdict::Tie), "\"tie\"");
        assert_eq!(j(SideStatus::Running), "\"running\"");
        assert_eq!(j(CompareId(4)), "4");
    }

    #[test]
    fn plan2_database_migrates_to_004() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let key = super::super::key::DbKey::generate().unwrap();
        k.store(&key).unwrap();
        {
            let mut conn = Connection::open(d.path().join(DB_FILE)).unwrap();
            conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key.to_hex()))
                .unwrap();
            Migrations::new(vec![
                M::up(include_str!("migrations/001_init.sql")),
                M::up(include_str!("migrations/002_library_presets_remote.sql")),
                M::up(include_str!("migrations/003_models_autoincrement.sql")),
            ])
            .to_latest(&mut conn)
            .unwrap();
            conn.execute_batch(
                "INSERT INTO conversations (id, title, created_at, updated_at, model_id, preset_id, active_leaf_id, pinned)
                   VALUES (1, 'Kept page', 10, 20, NULL, NULL, NULL, 0);",
            )
            .unwrap();
        }
        let s = open(d.path(), &k);
        let n = |sql: &str| -> i64 { s.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(n("SELECT count(*) FROM conversations"), 1);
        assert_eq!(n("SELECT count(*) FROM compare_sessions"), 0);
        assert_eq!(n("SELECT count(*) FROM compare_votes"), 0);
        assert_eq!(n("PRAGMA user_version"), 11);
        let id = create_session(&s, "p", (1, "A"), (2, "B")).unwrap();
        assert_eq!(list_sessions(&s).unwrap()[0].id, id);
    }
}
