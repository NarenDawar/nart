use super::Store;
use crate::error::Result;
use rusqlite::{OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

pub fn get<T: DeserializeOwned>(store: &Store, key: &str) -> Result<Option<T>> {
    let raw: Option<String> = store
        .conn()
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    match raw {
        Some(s) => Ok(Some(serde_json::from_str(&s)?)),
        None => Ok(None),
    }
}

pub fn set<T: Serialize>(store: &Store, key: &str, v: &T) -> Result<()> {
    let json = serde_json::to_string(v)?;
    store.conn().execute(
        "INSERT INTO settings (key, value_json) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
        params![key, json],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    #[test]
    fn set_get_overwrite_and_missing() {
        let (_d, _k, s) = fresh();
        assert_eq!(get::<u32>(&s, "ctx").unwrap(), None);
        set(&s, "ctx", &4096u32).unwrap();
        set(&s, "ctx", &8192u32).unwrap();
        assert_eq!(get::<u32>(&s, "ctx").unwrap(), Some(8192));
        set(&s, "names", &vec!["a".to_string()]).unwrap();
        assert_eq!(
            get::<Vec<String>>(&s, "names").unwrap(),
            Some(vec!["a".to_string()])
        );
    }
}
