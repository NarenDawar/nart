pub mod conversations;
pub mod key;
pub mod models;
pub mod network_log;
pub mod settings;

use crate::error::{AppError, Result};
use key::{DbKey, KeySource};
use rusqlite::Connection;
use rusqlite_migration::{M, Migrations};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub const DB_FILE: &str = "localchat.db";

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![M::up(include_str!("migrations/001_init.sql"))])
}

/// Current time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Store")
    }
}

/// Why `Store::reset` failed.
#[derive(Debug)]
pub struct ResetError {
    /// Nothing was deleted and the store still works.
    pub kept: bool,
    /// The raw reason, for the log only.
    pub cause: AppError,
}

#[derive(Debug)]
pub enum OpenOutcome {
    Opened(Store),
    /// The database file exists but the credential store has no key for it.
    /// Nothing was created or modified.
    KeyMissing,
    /// The database file exists and a key is stored, but that key does not
    /// unlock it (a data folder copied from another PC, or a damaged file).
    /// Nothing was created or modified.
    WrongKey,
}

fn db_path(dir: &Path) -> PathBuf {
    dir.join(DB_FILE)
}

impl Store {
    /// Open the encrypted database in `dir`.
    ///
    /// A new key is generated only when no database file exists. If the file
    /// exists and the key store has no key, returns `KeyMissing` and touches nothing.
    pub fn open_or_create(dir: &Path, keys: &dyn KeySource) -> Result<OpenOutcome> {
        let path = db_path(dir);
        let key = if path.try_exists()? {
            match keys.load()? {
                Some(k) => k,
                None => return Ok(OpenOutcome::KeyMissing),
            }
        } else {
            std::fs::create_dir_all(dir)?;
            match keys.load()? {
                Some(k) => k,
                None => {
                    let k = DbKey::generate()?;
                    // Store the key before the database exists, so a crash
                    // can never leave a database without its key.
                    keys.store(&k)?;
                    k
                }
            }
        };
        let Some(conn) = Self::open_keyed(&path, &key)? else {
            return Ok(OpenOutcome::WrongKey);
        };
        Ok(OpenOutcome::Opened(Store {
            conn: Mutex::new(conn),
        }))
    }

    fn open_connection(path: &Path, key: &DbKey) -> Result<Connection> {
        Self::open_keyed(path, key)?.ok_or_else(|| {
            AppError::Database("the database could not be unlocked with the stored key".into())
        })
    }

    /// Opens the database with `key`. `None` when the key does not unlock
    /// it; any other failure (the file is busy, a disk error) is an error.
    fn open_keyed(path: &Path, key: &DbKey) -> Result<Option<Connection>> {
        let mut conn = Connection::open(path)?;
        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key.to_hex()))?;
        // Reading the schema fails here with "not a database" if the key is
        // wrong (SQLCipher cannot tell a wrong key from a damaged file).
        match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::NotADatabase =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        }
        conn.execute_batch(
            "PRAGMA cipher_memory_security = ON;
             PRAGMA secure_delete = ON;
             PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;",
        )?;
        migrations().to_latest(&mut conn)?;
        conn.execute(
            "UPDATE messages SET status = 'interrupted' WHERE status = 'streaming'",
            [],
        )?;
        Ok(Some(conn))
    }

    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Rebuilds the file without its free pages and empties the write-ahead
    /// log, so deleted text does not linger in unused space (spec 6.6,
    /// with `secure_delete`). Holds the connection for as long as it takes,
    /// so call it off the interface thread.
    pub fn vacuum(&self) -> Result<()> {
        self.conn()
            .execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    /// Delete everything this store holds and start over with an empty
    /// database and a new key, without replacing the `Store` itself (the
    /// network door and running tasks keep their handle to it).
    ///
    /// The connection lock is held throughout, so nobody sees the stand-in.
    /// The open file is closed first because Windows will not delete a file
    /// that is open. If the delete fails while the database file and its key
    /// are still there, the original database is opened again and the error
    /// says `kept`: nothing was deleted and the store works as before.
    /// Otherwise (`kept` false) the store stays unusable until the app is
    /// restarted, and the next launch creates a fresh database if needed.
    pub fn reset(&self, dir: &Path, keys: &dyn KeySource) -> std::result::Result<(), ResetError> {
        self.reset_using(dir, keys, Self::wipe)
    }

    pub(crate) fn reset_using(
        &self,
        dir: &Path,
        keys: &dyn KeySource,
        wipe: impl FnOnce(&Path, &dyn KeySource) -> Result<()>,
    ) -> std::result::Result<(), ResetError> {
        let mut conn = self.conn();
        let old_key = keys.load().ok().flatten();
        *conn = Connection::open_in_memory().map_err(|e| ResetError {
            kept: false,
            cause: e.into(),
        })?;
        if let Err(cause) = wipe(dir, keys) {
            let path = db_path(dir);
            if path.try_exists().unwrap_or(false)
                && let Some(key) = &old_key
                && let Ok(original) = Self::open_connection(&path, key)
            {
                *conn = original;
                return Err(ResetError { kept: true, cause });
            }
            return Err(ResetError { kept: false, cause });
        }
        let fresh = DbKey::generate().and_then(|key| {
            keys.store(&key)?;
            std::fs::create_dir_all(dir)?;
            Self::open_connection(&db_path(dir), &key)
        });
        match fresh {
            Ok(c) => {
                *conn = c;
                Ok(())
            }
            Err(cause) => Err(ResetError { kept: false, cause }),
        }
    }

    /// Delete the database files and the stored key.
    pub fn wipe(dir: &Path, keys: &dyn KeySource) -> Result<()> {
        let base = db_path(dir);
        for suffix in ["-wal", "-shm", "-journal", ""] {
            let mut p = base.clone().into_os_string();
            p.push(suffix);
            match std::fs::remove_file(PathBuf::from(p)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        keys.delete()
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;
    use key::MemoryKeySource;

    pub fn open(dir: &Path, keys: &dyn KeySource) -> Store {
        match Store::open_or_create(dir, keys).unwrap() {
            OpenOutcome::Opened(s) => s,
            OpenOutcome::KeyMissing => panic!("key missing"),
            OpenOutcome::WrongKey => panic!("wrong key"),
        }
    }

    pub fn fresh() -> (tempfile::TempDir, MemoryKeySource, Store) {
        let d = tempfile::tempdir().unwrap();
        let k = MemoryKeySource::default();
        let s = open(d.path(), &k);
        (d, k, s)
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;
    use crate::store::conversations::*;
    use key::MemoryKeySource;
    use tempfile::tempdir;

    #[test]
    fn creates_db_and_key_on_first_run() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        assert!(matches!(
            Store::open_or_create(d.path(), &k).unwrap(),
            OpenOutcome::Opened(_)
        ));
        assert!(k.load().unwrap().is_some());
    }

    #[test]
    fn file_is_not_plaintext_sqlite() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        {
            let s = open(d.path(), &k);
            let c = create_conversation(&s, "secret title", None).unwrap();
            insert_message(&s, NewMessage::user(c, None, "secret text")).unwrap();
        }
        let bytes = std::fs::read(d.path().join(DB_FILE)).unwrap();
        assert!(bytes.len() >= 16);
        assert_ne!(&bytes[..16], b"SQLite format 3\0");
        assert!(!bytes.windows(11).any(|w| w == b"secret text"));
    }

    #[test]
    fn missing_key_with_existing_db_is_an_error() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        drop(open(d.path(), &k));
        let path = d.path().join(DB_FILE);
        let before = std::fs::metadata(&path).unwrap();
        let wal_before = d.path().join(format!("{DB_FILE}-wal")).exists();

        k.delete().unwrap();
        let out = Store::open_or_create(d.path(), &k).unwrap();
        assert!(matches!(out, OpenOutcome::KeyMissing));

        // No new key was invented, and the file is untouched.
        assert!(k.load().unwrap().is_none());
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(before.len(), after.len());
        assert_eq!(before.modified().unwrap(), after.modified().unwrap());
        assert_eq!(wal_before, d.path().join(format!("{DB_FILE}-wal")).exists());
    }

    #[test]
    fn wrong_key_fails_to_open() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        drop(open(d.path(), &k));
        let size = std::fs::metadata(d.path().join(DB_FILE)).unwrap().len();
        k.store(&DbKey::generate().unwrap()).unwrap();
        let out = Store::open_or_create(d.path(), &k).unwrap();
        assert!(matches!(out, OpenOutcome::WrongKey));
        assert_eq!(
            std::fs::metadata(d.path().join(DB_FILE)).unwrap().len(),
            size
        );
    }

    #[test]
    fn reopens_with_same_key() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        {
            let s = open(d.path(), &k);
            create_conversation(&s, "kept", None).unwrap();
        }
        let s = open(d.path(), &k);
        assert_eq!(list_conversations(&s, None).unwrap().len(), 1);
    }

    #[test]
    fn secure_delete_is_on() {
        let (_d, _k, s) = fresh();
        let v: i64 = s
            .conn()
            .query_row("PRAGMA secure_delete", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 1);
    }

    #[test]
    fn vacuum_leaves_no_free_pages_and_keeps_the_data() {
        let (_d, _k, s) = fresh();
        let keep = create_conversation(&s, "keep", None).unwrap();
        insert_message(&s, NewMessage::user(keep, None, "kept")).unwrap();
        let gone = create_conversation(&s, "gone", None).unwrap();
        let big = "x".repeat(200_000);
        insert_message(&s, NewMessage::user(gone, None, &big)).unwrap();
        delete_conversation(&s, gone).unwrap();
        let free = |s: &Store| -> i64 {
            s.conn()
                .query_row("PRAGMA freelist_count", [], |r| r.get(0))
                .unwrap()
        };
        assert!(free(&s) > 0);
        s.vacuum().unwrap();
        assert_eq!(free(&s), 0);
        assert_eq!(list_conversations(&s, None).unwrap().len(), 1);
    }

    #[test]
    fn startup_marks_streaming_as_interrupted() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let id;
        {
            let s = open(d.path(), &k);
            let c = create_conversation(&s, "t", None).unwrap();
            let u = insert_message(&s, NewMessage::user(c, None, "hi")).unwrap();
            id = insert_message(
                &s,
                NewMessage {
                    conversation_id: c,
                    parent_id: Some(u),
                    role: Role::Assistant,
                    content: "partial".into(),
                    status: MessageStatus::Streaming,
                    model_id: None,
                    token_count: None,
                },
            )
            .unwrap();
        }
        let s = open(d.path(), &k);
        let m = get_message(&s, id).unwrap();
        assert_eq!(m.status, MessageStatus::Interrupted);
        assert_eq!(m.content, "partial");
    }

    #[test]
    fn reset_replaces_the_database_and_the_key_in_place() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let s = open(d.path(), &k);
        let c = create_conversation(&s, "secret title", None).unwrap();
        insert_message(&s, NewMessage::user(c, None, "secret text")).unwrap();
        let old_key = k.load().unwrap().unwrap();

        s.reset(d.path(), &k).unwrap();

        // The same handle works and is empty.
        assert!(list_conversations(&s, None).unwrap().is_empty());
        create_conversation(&s, "after", None).unwrap();
        // A different key now guards a different file.
        assert_ne!(k.load().unwrap().unwrap(), old_key);
        drop(s);
        let bytes = std::fs::read(d.path().join(DB_FILE)).unwrap();
        assert!(!bytes.windows(11).any(|w| w == b"secret text"));
        let reopened = open(d.path(), &k);
        assert_eq!(list_conversations(&reopened, None).unwrap().len(), 1);
    }

    #[test]
    fn a_failed_delete_with_the_files_still_there_keeps_the_store_working() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let s = open(d.path(), &k);
        let c = create_conversation(&s, "keep me", None).unwrap();
        insert_message(&s, NewMessage::user(c, None, "still here")).unwrap();
        let key = k.load().unwrap().unwrap();

        // The main file cannot be removed (an indexer holds it).
        let err = s
            .reset_using(d.path(), &k, |_, _| {
                Err(AppError::Io("Access is denied. (os error 5)".into()))
            })
            .unwrap_err();
        assert!(err.kept);
        assert!(matches!(err.cause, AppError::Io(_)));
        // Same handle, same data, same key.
        assert_eq!(list_conversations(&s, None).unwrap().len(), 1);
        assert_eq!(k.load().unwrap().unwrap(), key);
        create_conversation(&s, "and writable", None).unwrap();
    }

    #[test]
    fn a_failed_delete_after_the_file_is_gone_says_the_store_is_broken() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let s = open(d.path(), &k);
        create_conversation(&s, "x", None).unwrap();
        // The file goes, then removing the key fails.
        let err = s
            .reset_using(d.path(), &k, |dir, _| {
                std::fs::remove_file(db_path(dir)).unwrap();
                Err(AppError::KeyStore("credential store busy".into()))
            })
            .unwrap_err();
        assert!(!err.kept);
        assert!(list_conversations(&s, None).is_err());
    }

    #[test]
    fn wipe_removes_db_and_key() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        drop(open(d.path(), &k));
        Store::wipe(d.path(), &k).unwrap();
        assert!(!d.path().join(DB_FILE).exists());
        assert!(k.load().unwrap().is_none());
        // wiping again is fine
        Store::wipe(d.path(), &k).unwrap();
    }
}
