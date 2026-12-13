//! Projects: a name, instructions added to its pages' system prompt, an optional folder.
use super::{Store, now_ms};
use crate::error::{AppError, Result};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_INSTRUCTIONS_CHARS: usize = 2000;
pub const MSG_NAME_EMPTY: &str = "Give the project a name.";
pub fn msg_name_long() -> String {
    format!("Keep the name under {MAX_NAME_CHARS} characters.")
}
pub fn msg_instructions_long() -> String {
    format!("Keep the instructions under {MAX_INSTRUCTIONS_CHARS} characters.")
}
pub const MSG_MISSING: &str = "That project is no longer there.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ProjectId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub instructions: String,
    pub folder: Option<String>,
    pub created_at: i64,
    pub page_count: u32,
    /// When the folder index was last brought up to date, in seconds.
    pub indexed_at: Option<i64>,
}

const SELECT: &str = "SELECT p.id, p.name, p.instructions, p.folder, p.created_at, p.indexed_at,
        (SELECT count(*) FROM conversations c WHERE c.project_id = p.id)
     FROM projects p";

fn from_row(r: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: ProjectId(r.get(0)?),
        name: r.get(1)?,
        instructions: r.get(2)?,
        folder: r.get(3)?,
        created_at: r.get(4)?,
        indexed_at: r.get(5)?,
        page_count: r.get::<_, i64>(6)?.max(0) as u32,
    })
}

fn missing() -> AppError {
    AppError::Invalid(MSG_MISSING.into())
}

/// Trimmed name, or the refusal for an empty or long one.
fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::Invalid(MSG_NAME_EMPTY.into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::Invalid(msg_name_long()));
    }
    Ok(name)
}

pub fn list(store: &Store) -> Result<Vec<Project>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!("{SELECT} ORDER BY p.name COLLATE NOCASE, p.id"))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(store: &Store, id: ProjectId) -> Result<Project> {
    store
        .conn()
        .query_row(
            &format!("{SELECT} WHERE p.id = ?1"),
            params![id.0],
            from_row,
        )
        .optional()?
        .ok_or_else(missing)
}

pub fn create(store: &Store, name: &str) -> Result<Project> {
    let name = check_name(name)?;
    let id = {
        let conn = store.conn();
        conn.execute(
            "INSERT INTO projects (name, created_at) VALUES (?1, ?2)",
            params![name, now_ms()],
        )?;
        ProjectId(conn.last_insert_rowid())
    };
    get(store, id)
}

/// Runs one UPDATE on a project and returns it; an unknown id is MSG_MISSING.
fn update(store: &Store, id: ProjectId, sql: &str, value: Option<&str>) -> Result<Project> {
    let n = store.conn().execute(sql, params![value, id.0])?;
    if n == 0 {
        return Err(missing());
    }
    get(store, id)
}

pub fn rename(store: &Store, id: ProjectId, name: &str) -> Result<Project> {
    let name = check_name(name)?;
    update(
        store,
        id,
        "UPDATE projects SET name = ?1 WHERE id = ?2",
        Some(name),
    )
}

pub fn set_instructions(store: &Store, id: ProjectId, text: &str) -> Result<Project> {
    let text = text.trim();
    if text.chars().count() > MAX_INSTRUCTIONS_CHARS {
        return Err(AppError::Invalid(msg_instructions_long()));
    }
    update(
        store,
        id,
        "UPDATE projects SET instructions = ?1 WHERE id = ?2",
        Some(text),
    )
}

/// Stores the folder as given; checking it is the caller's job.
pub fn set_folder(store: &Store, id: ProjectId, folder: Option<&str>) -> Result<Project> {
    update(
        store,
        id,
        "UPDATE projects SET folder = ?1 WHERE id = ?2",
        folder,
    )
}

/// Deletes the project. Its pages are kept and moved out of it.
pub fn delete(store: &Store, id: ProjectId) -> Result<()> {
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE conversations SET project_id = NULL WHERE project_id = ?1",
        params![id.0],
    )?;
    // Remove the index rows explicitly, chunks first so the FTS trigger fires
    // even on a connection where foreign keys are off.
    tx.execute(
        "DELETE FROM chunks WHERE file_id IN
            (SELECT id FROM project_files WHERE project_id = ?1)",
        params![id.0],
    )?;
    tx.execute(
        "DELETE FROM project_files WHERE project_id = ?1",
        params![id.0],
    )?;
    tx.execute("DELETE FROM projects WHERE id = ?1", params![id.0])?;
    tx.commit()?;
    Ok(())
}

/// The block for the system prompt, or None when the instructions are empty
/// or the project is gone.
pub fn prompt_block(store: &Store, id: ProjectId) -> Option<String> {
    let p = get(store, id).ok()?;
    if p.instructions.is_empty() {
        return None;
    }
    Some(format!(
        "Instructions for this project:\n{}",
        p.instructions
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::{create_conversation, get_conversation, list_conversations};
    use crate::store::testutil::fresh;

    fn invalid(r: Result<impl std::fmt::Debug>) -> String {
        match r {
            Err(AppError::Invalid(m)) => m,
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn create_rename_and_name_refusals() {
        let (_d, _k, s) = fresh();
        let p = create(&s, "  Thesis  ").unwrap();
        assert_eq!(p.name, "Thesis");
        assert_eq!(p.instructions, "");
        assert_eq!(p.folder, None);
        assert_eq!(p.indexed_at, None);
        assert_eq!(p.page_count, 0);
        assert_eq!(invalid(create(&s, "   ")), MSG_NAME_EMPTY);
        assert_eq!(invalid(create(&s, &"x".repeat(61))), msg_name_long());
        assert!(create(&s, &"é".repeat(60)).is_ok());
        assert_eq!(rename(&s, p.id, "Book").unwrap().name, "Book");
        assert_eq!(invalid(rename(&s, p.id, "")), MSG_NAME_EMPTY);
        assert_eq!(invalid(rename(&s, ProjectId(999), "x")), MSG_MISSING);
        assert_eq!(invalid(get(&s, ProjectId(999))), MSG_MISSING);
    }

    #[test]
    fn list_is_by_name_with_page_counts() {
        let (_d, _k, s) = fresh();
        let b = create(&s, "beta").unwrap();
        let a = create(&s, "Alpha").unwrap();
        create_conversation(&s, "one", None, Some(b.id)).unwrap();
        create_conversation(&s, "two", None, Some(b.id)).unwrap();
        create_conversation(&s, "loose", None, None).unwrap();
        let l = list(&s).unwrap();
        assert_eq!(
            l.iter().map(|p| (p.id, p.page_count)).collect::<Vec<_>>(),
            vec![(a.id, 0), (b.id, 2)]
        );
    }

    #[test]
    fn instructions_limit_and_prompt_block() {
        let (_d, _k, s) = fresh();
        let p = create(&s, "P").unwrap();
        assert_eq!(prompt_block(&s, p.id), None);
        let too_long = "x".repeat(MAX_INSTRUCTIONS_CHARS + 1);
        assert_eq!(
            invalid(set_instructions(&s, p.id, &too_long)),
            msg_instructions_long()
        );
        let p = set_instructions(&s, p.id, "  Use British spelling.  ").unwrap();
        assert_eq!(p.instructions, "Use British spelling.");
        assert_eq!(
            prompt_block(&s, p.id).as_deref(),
            Some("Instructions for this project:\nUse British spelling.")
        );
        set_instructions(&s, p.id, "").unwrap();
        assert_eq!(prompt_block(&s, p.id), None);
        assert_eq!(prompt_block(&s, ProjectId(999)), None);
    }

    #[test]
    fn set_folder_stores_as_given() {
        let (_d, _k, s) = fresh();
        let p = create(&s, "P").unwrap();
        let p = set_folder(&s, p.id, Some(r"C:\notes")).unwrap();
        assert_eq!(p.folder.as_deref(), Some(r"C:\notes"));
        assert_eq!(set_folder(&s, p.id, None).unwrap().folder, None);
    }

    #[test]
    fn delete_keeps_pages_and_moves_them_out() {
        let (_d, _k, s) = fresh();
        let p = create(&s, "P").unwrap();
        let c = create_conversation(&s, "kept", None, Some(p.id)).unwrap();
        assert_eq!(get_conversation(&s, c).unwrap().project_id, Some(p.id));
        delete(&s, p.id).unwrap();
        assert_eq!(get_conversation(&s, c).unwrap().project_id, None);
        assert_eq!(list_conversations(&s, None).unwrap().len(), 1);
        assert!(list(&s).unwrap().is_empty());
        delete(&s, ProjectId(999)).unwrap();
    }

    #[test]
    fn delete_also_removes_the_project_index() {
        let (_d, _k, s) = fresh();
        let p = create(&s, "P").unwrap();
        s.conn()
            .execute(
                "INSERT INTO project_files (project_id, rel_path, size, mtime, status)
                 VALUES (?1, 'a.txt', 3, 1, 'ok')",
                params![p.id.0],
            )
            .unwrap();
        let file_id = s.conn().last_insert_rowid();
        s.conn()
            .execute(
                "INSERT INTO chunks (file_id, ord, start_line, text) VALUES (?1, 0, 1, 'alpha')",
                params![file_id],
            )
            .unwrap();
        assert_eq!(
            s.conn()
                .query_row("SELECT count(*) FROM chunks_fts", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );

        delete(&s, p.id).unwrap();
        for table in ["project_files", "chunks", "chunks_fts"] {
            let n: i64 = s
                .conn()
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table} still has rows");
        }
    }

    #[test]
    fn set_project_and_project_of() {
        use crate::store::conversations::{ConversationId, project_of, set_project};
        let (_d, _k, s) = fresh();
        let p = create(&s, "P").unwrap();
        let c = create_conversation(&s, "page", None, None).unwrap();
        assert_eq!(project_of(&s, c).unwrap(), None);
        set_project(&s, c, Some(p.id)).unwrap();
        assert_eq!(project_of(&s, c).unwrap(), Some(p.id));
        set_project(&s, c, None).unwrap();
        assert_eq!(project_of(&s, c).unwrap(), None);
        assert!(set_project(&s, ConversationId(999), None).is_err());
    }
}
