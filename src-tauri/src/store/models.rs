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

pub fn get(store: &Store, id: i64) -> Result<InstalledModel> {
    list_installed(store)?
        .into_iter()
        .find(|m| m.id == id)
        .ok_or(AppError::NotFound)
}

/// Points rows at new files, all or none. Used when the model folder moves.
pub fn set_paths(store: &Store, paths: &[(i64, String)]) -> Result<()> {
    let mut conn = store.conn();
    let tx = conn.transaction()?;
    for (id, path) in paths {
        let n = tx.execute(
            "UPDATE models SET path = ?1 WHERE id = ?2",
            params![path, id],
        )?;
        if n == 0 {
            return Err(AppError::NotFound);
        }
    }
    tx.commit()?;
    Ok(())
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

/// Where model `id`'s picture add-on is saved, if it has been downloaded.
pub fn projector_path(store: &Store, id: i64) -> Result<Option<String>> {
    let conn = store.conn();
    let mut stmt = conn.prepare("SELECT projector_path FROM models WHERE id = ?1")?;
    let mut rows = stmt.query(params![id])?;
    match rows.next()? {
        Some(r) => Ok(r.get(0)?),
        None => Err(AppError::NotFound),
    }
}

/// Records (or with `None` clears) model `id`'s picture add-on.
pub fn set_projector_path(store: &Store, id: i64, path: Option<&str>) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE models SET projector_path = ?1 WHERE id = ?2",
        params![path, id],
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
        assert_eq!(projector_path(&s, id).unwrap(), None);
        set_projector_path(&s, id, Some("models/m.mmproj-F16.gguf")).unwrap();
        assert_eq!(
            projector_path(&s, id).unwrap().as_deref(),
            Some("models/m.mmproj-F16.gguf")
        );
        set_projector_path(&s, id, None).unwrap();
        assert_eq!(projector_path(&s, id).unwrap(), None);
        assert!(matches!(projector_path(&s, 999), Err(AppError::NotFound)));
        assert!(matches!(
            set_projector_path(&s, 999, None),
            Err(AppError::NotFound)
        ));
        assert_eq!(get(&s, id).unwrap().file, "m.gguf");
        assert!(matches!(get(&s, 999), Err(AppError::NotFound)));
        set_paths(&s, &[(id, "elsewhere/m.gguf".into())]).unwrap();
        assert_eq!(get(&s, id).unwrap().path, "elsewhere/m.gguf");
        // All or none: one unknown id leaves the known row as it was.
        assert!(set_paths(&s, &[(id, "x".into()), (999, "y".into())]).is_err());
        assert_eq!(get(&s, id).unwrap().path, "elsewhere/m.gguf");
        remove_installed(&s, id).unwrap();
        assert!(list_installed(&s).unwrap().is_empty());
        // An id is never handed out again, not even the highest one.
        let again = |file: &str| InstalledModel {
            id: 0,
            source: "huggingface".into(),
            repo: "org/repo".into(),
            file: file.into(),
            quant: None,
            size_bytes: 1,
            license: None,
            path: file.into(),
            sha256: "ab".into(),
            installed_at: 0,
            last_used: None,
        };
        let a = register_installed(&s, again("a.gguf")).unwrap();
        remove_installed(&s, a).unwrap();
        let b = register_installed(&s, again("b.gguf")).unwrap();
        assert_ne!(a, b);
        assert!(b > a);
        let c = register_installed(&s, again("c.gguf")).unwrap();
        remove_installed(&s, b).unwrap();
        let d = register_installed(&s, again("d.gguf")).unwrap();
        assert!(d > c);
        assert!(matches!(remove_installed(&s, id), Err(AppError::NotFound)));
    }
}
