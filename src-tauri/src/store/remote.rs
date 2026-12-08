//! The saved remote engine (one at a time).
//!
//! `remote_engines.secret` holds the connection key. It lives only here, in
//! the encrypted database (with `secure_delete` on, so forgetting it
//! overwrites it). Nothing in this file returns it except `secret_of`, which
//! hands it back as a `Secret` (no `Serialize`, redacted `Debug`) for the
//! router to connect with. `RemoteRow` has no secret field at all, so a view
//! built from it cannot leak one.

use super::{Store, now_ms};
use crate::error::{AppError, Result};
use crate::net::Secret;
use rusqlite::{OptionalExtension, params};

/// The saved remote engine, without its secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRow {
    pub id: i64,
    /// What the app calls it: the engine's host name.
    pub label: String,
    /// The engine's base address (no path, no key).
    pub url: String,
    /// The model it served the last time it was reached.
    pub last_model: Option<String>,
    /// Its context size the last time it was reached (the server's own).
    pub last_context: Option<u32>,
    pub created_at: i64,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RemoteRow> {
    let ctx: Option<i64> = r.get(4)?;
    Ok(RemoteRow {
        id: r.get(0)?,
        label: r.get(1)?,
        url: r.get(2)?,
        last_model: r.get(3)?,
        last_context: ctx.and_then(|c| u32::try_from(c).ok()),
        created_at: r.get(5)?,
    })
}

/// The saved engine, if there is one.
pub fn saved(store: &Store) -> Result<Option<RemoteRow>> {
    Ok(store
        .conn()
        .query_row(
            "SELECT id, label, url, last_model, last_context, created_at
             FROM remote_engines ORDER BY id LIMIT 1",
            [],
            row,
        )
        .optional()?)
}

/// The engine with `id`, if it is still saved.
pub fn get(store: &Store, id: i64) -> Result<Option<RemoteRow>> {
    Ok(store
        .conn()
        .query_row(
            "SELECT id, label, url, last_model, last_context, created_at
             FROM remote_engines WHERE id = ?1",
            [id],
            row,
        )
        .optional()?)
}

/// The key of engine `id`. Only the router calls this, to connect.
pub(crate) fn secret_of(store: &Store, id: i64) -> Result<Secret> {
    let s: Option<String> = store
        .conn()
        .query_row(
            "SELECT secret FROM remote_engines WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    s.map(Secret::new).ok_or(AppError::NotFound)
}

/// What `save` stores.
pub struct NewRemote<'a> {
    pub label: &'a str,
    pub url: &'a str,
    pub secret: &'a Secret,
    pub model: &'a str,
    pub context: u32,
}

/// Saves the engine, replacing the saved one if there is one. The row keeps
/// its id, so pages that use the remote engine keep using it (each notebook
/// session prints a new code for the same engine). Returns the id.
pub fn save(store: &Store, e: &NewRemote<'_>) -> Result<i64> {
    let mut conn = store.conn();
    let tx = conn.transaction()?;
    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM remote_engines ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let id = match existing {
        Some(id) => {
            tx.execute(
                "UPDATE remote_engines
                 SET label = ?2, url = ?3, secret = ?4, last_model = ?5, last_context = ?6
                 WHERE id = ?1",
                params![
                    id,
                    e.label,
                    e.url,
                    e.secret.expose(),
                    e.model,
                    i64::from(e.context)
                ],
            )?;
            // One engine at a time: nothing else is kept.
            tx.execute("DELETE FROM remote_engines WHERE id <> ?1", [id])?;
            id
        }
        None => {
            tx.execute(
                "INSERT INTO remote_engines (label, url, secret, last_model, last_context, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    e.label,
                    e.url,
                    e.secret.expose(),
                    e.model,
                    i64::from(e.context),
                    now_ms()
                ],
            )?;
            tx.last_insert_rowid()
        }
    };
    tx.commit()?;
    Ok(id)
}

/// Notes what the engine served when it was last reached.
pub fn note_seen(store: &Store, id: i64, model: &str, context: u32) -> Result<()> {
    store.conn().execute(
        "UPDATE remote_engines SET last_model = ?2, last_context = ?3 WHERE id = ?1",
        params![id, model, i64::from(context)],
    )?;
    Ok(())
}

/// Removes the saved engine and its key. Pages that used it keep their
/// history and name the model; they open read-only until switched.
/// Returns whether there was one.
pub fn forget(store: &Store) -> Result<bool> {
    let n = store.conn().execute("DELETE FROM remote_engines", [])?;
    Ok(n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    const KEY: &str = "STORE-SENTINEL-0123456789abcdefghijklmn";

    fn new<'a>(secret: &'a Secret, model: &'a str) -> NewRemote<'a> {
        NewRemote {
            label: "abc.trycloudflare.com",
            url: "https://abc.trycloudflare.com/",
            secret,
            model,
            context: 16384,
        }
    }

    #[test]
    fn one_engine_at_a_time_and_the_id_is_kept() {
        let (_d, _k, s) = fresh();
        assert_eq!(saved(&s).unwrap(), None);
        let key = Secret::new(KEY);
        let id = save(&s, &new(&key, "Big 32B")).unwrap();
        let r = saved(&s).unwrap().unwrap();
        assert_eq!(r.id, id);
        assert_eq!(r.last_model.as_deref(), Some("Big 32B"));
        assert_eq!(r.last_context, Some(16384));
        assert!(!format!("{r:?}").contains(KEY));
        assert_eq!(secret_of(&s, id).unwrap().expose(), KEY);

        let key2 = Secret::new("SECOND-0123456789abcdefghijklmnopqrstu");
        let id2 = save(&s, &new(&key2, "Bigger 70B")).unwrap();
        assert_eq!(id2, id);
        let n: i64 = s
            .conn()
            .query_row("SELECT COUNT(*) FROM remote_engines", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(secret_of(&s, id).unwrap(), key2);

        assert!(forget(&s).unwrap());
        assert_eq!(saved(&s).unwrap(), None);
        assert!(matches!(secret_of(&s, id), Err(AppError::NotFound)));
        assert!(!forget(&s).unwrap());
    }
}
