use super::{Store, now_ms};
use crate::error::{AppError, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// A model file that is on disk and verified. `id` is ignored by `register_installed`.
/// `installed_at` of 0 means "now".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModel {
    pub id: i64,
    pub source: String,
    pub repo: String,
    pub file: String,
    pub quant: Option<String>,
    pub size_bytes: i64,
    pub license: Option<String>,
    pub path: String,
    pub sha256: String,
    pub installed_at: i64,
    pub last_used: Option<i64>,
}

pub fn register_installed(store: &Store, m: InstalledModel) -> Result<i64> {
    let at = if m.installed_at == 0 {
        now_ms()
    } else {
        m.installed_at
    };
    let conn = store.conn();
    conn.execute(
        "INSERT INTO models (source, repo, file, quant, size_bytes, license, path, sha256, installed_at, last_used)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            m.source, m.repo, m.file, m.quant, m.size_bytes, m.license, m.path, m.sha256, at,
            m.last_used
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list_installed(store: &Store) -> Result<Vec<InstalledModel>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT id, source, repo, file, quant, size_bytes, license, path, sha256, installed_at, last_used
         FROM models ORDER BY id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(InstalledModel {
            id: r.get(0)?,
            source: r.get(1)?,
            repo: r.get(2)?,
            file: r.get(3)?,
            quant: r.get(4)?,
            size_bytes: r.get(5)?,
            license: r.get(6)?,
            path: r.get(7)?,
            sha256: r.get(8)?,
            installed_at: r.get(9)?,
            last_used: r.get(10)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Note that a model was just used, for "recently used" ordering in the library.
pub fn touch_last_used(store: &Store, id: i64) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE models SET last_used = ?1 WHERE id = ?2",
        params![now_ms(), id],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

pub fn remove_installed(store: &Store, id: i64) -> Result<()> {
    let n = store
        .conn()
        .execute("DELETE FROM models WHERE id = ?1", params![id])?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    #[test]
    fn register_list_remove() {
        let (_d, _k, s) = fresh();
        let m = InstalledModel {
            id: 0,
            source: "huggingface".into(),
            repo: "org/repo".into(),
            file: "m.gguf".into(),
            quant: Some("Q4_K_M".into()),
            size_bytes: 123,
            license: None,
            path: "models/m.gguf".into(),
            sha256: "ab".into(),
            installed_at: 0,
            last_used: None,
        };
        let id = register_installed(&s, m).unwrap();
        let all = list_installed(&s).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, id);
        assert!(all[0].installed_at > 0);
        assert_eq!(all[0].last_used, None);
        touch_last_used(&s, id).unwrap();
        assert!(list_installed(&s).unwrap()[0].last_used.unwrap() > 0);
        assert!(matches!(touch_last_used(&s, 999), Err(AppError::NotFound)));
        remove_installed(&s, id).unwrap();
        assert!(list_installed(&s).unwrap().is_empty());
        assert!(matches!(remove_installed(&s, id), Err(AppError::NotFound)));
    }
}
