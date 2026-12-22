pub mod about;
pub mod canvas;
pub mod compare;
pub mod conversations;
pub mod key;
pub mod models;
pub mod network_log;
pub mod passphrase;
pub mod presets;
pub mod projects;
pub mod remote;
pub mod settings;

use crate::error::{AppError, Result};
use key::{DbKey, KeySource};
use rusqlite::Connection;
use rusqlite_migration::{M, Migrations};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub const DB_FILE: &str = "localchat.db";

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("migrations/001_init.sql")),
        M::up(include_str!("migrations/002_library_presets_remote.sql")),
        M::up(include_str!("migrations/003_models_autoincrement.sql")),
        M::up(include_str!("migrations/004_compare.sql")),
        M::up(include_str!("migrations/005_reasoning.sql")),
        M::up(include_str!("migrations/006_about_facts.sql")),
        M::up(include_str!("migrations/007_projects.sql")),
        M::up(include_str!("migrations/008_project_index.sql")),
        M::up(include_str!("migrations/009_chunk_vectors.sql")),
        M::up(include_str!("migrations/010_message_sources.sql")),
        M::up(include_str!("migrations/011_pictures.sql")),
        M::up(include_str!("migrations/012_tool_uses.sql")),
        M::up(include_str!("migrations/013_connections.sql")),
        M::up(include_str!("migrations/014_canvas.sql")),
    ])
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
        let Some(mut conn) = Self::try_key(path, key)? else {
            return Ok(None);
        };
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
        // A comparison side that was still being written when the app closed
        // will never finish. Keep the partial text and mark it failed.
        conn.execute(
            "UPDATE compare_sessions SET status_a = 'failed' WHERE status_a IN ('running', 'pending')",
            [],
        )?;
        conn.execute(
            "UPDATE compare_sessions SET status_b = 'failed' WHERE status_b IN ('running', 'pending')",
            [],
        )?;
        Ok(Some(conn))
    }

    pub(crate) fn from_connection(conn: Connection) -> Store {
        Store {
            conn: Mutex::new(conn),
        }
    }

    /// Opens the file and applies `key`; `None` when the key does not unlock it.
    pub(crate) fn try_key(path: &Path, key: &DbKey) -> Result<Option<Connection>> {
        let conn = Connection::open(path)?;
        conn.execute_batch(&key.pragma("key"))?;
        // Reading the schema fails here with "not a database" if the key is
        // wrong (SQLCipher cannot tell a wrong key from a damaged file).
        match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(_) => Ok(Some(conn)),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::NotADatabase =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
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
        // The database is gone, so a passphrase mode marker is stale too.
        passphrase::clear_markers(dir)?;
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
            let c = create_conversation(&s, "secret title", None, None).unwrap();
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
            create_conversation(&s, "kept", None, None).unwrap();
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
        let keep = create_conversation(&s, "keep", None, None).unwrap();
        insert_message(&s, NewMessage::user(keep, None, "kept")).unwrap();
        let gone = create_conversation(&s, "gone", None, None).unwrap();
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
            let c = create_conversation(&s, "t", None, None).unwrap();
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
        let c = create_conversation(&s, "secret title", None, None).unwrap();
        insert_message(&s, NewMessage::user(c, None, "secret text")).unwrap();
        let old_key = k.load().unwrap().unwrap();

        s.reset(d.path(), &k).unwrap();

        // The same handle works and is empty.
        assert!(list_conversations(&s, None).unwrap().is_empty());
        create_conversation(&s, "after", None, None).unwrap();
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
        let c = create_conversation(&s, "keep me", None, None).unwrap();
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
        create_conversation(&s, "and writable", None, None).unwrap();
    }

    #[test]
    fn a_failed_delete_after_the_file_is_gone_says_the_store_is_broken() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        let s = open(d.path(), &k);
        create_conversation(&s, "x", None, None).unwrap();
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

    /// A database exactly as Plan 1 left it (migration 001 only), with data in
    /// every table, closed again.
    fn plan1_database(dir: &Path, keys: &MemoryKeySource) {
        let key = DbKey::generate().unwrap();
        keys.store(&key).unwrap();
        let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key.to_hex()))
            .unwrap();
        Migrations::new(vec![M::up(include_str!("migrations/001_init.sql"))])
            .to_latest(&mut conn)
            .unwrap();
        conn.execute_batch(
            "INSERT INTO conversations (id, title, created_at, updated_at, model_id, preset_id, active_leaf_id, pinned)
               VALUES (1, 'Old page', 10, 20, 5, 9, 3, 1);
             INSERT INTO messages (id, conversation_id, parent_id, role, content, status, model_id, token_count, created_at)
               VALUES (1, 1, NULL, 'user', 'zebra question', 'complete', NULL, 4, 11),
                      (2, 1, 1, 'assistant', 'zebra answer', 'stopped', 5, 6, 12),
                      (3, 1, 2, 'user', 'follow up', 'complete', NULL, NULL, 13),
                      (4, 1, 2, 'user', 'edited follow up', 'complete', NULL, NULL, 14);
             INSERT INTO attachments (id, message_id, filename, extracted_text, byte_size)
               VALUES (1, 1, 'notes.txt', 'file text', 9);
             INSERT INTO condensations (id, conversation_id, first_message_id, last_message_id, summary, token_count, created_at)
               VALUES (1, 1, 1, 2, 'a summary', 3, 15);
             INSERT INTO models (id, source, repo, file, quant, size_bytes, license, path, sha256, installed_at, last_used)
               VALUES (5, 'huggingface', 'org/repo', 'm.gguf', 'Q4_K_M', 100, 'mit', 'models/m.gguf', 'ab', 1, 2);
             INSERT INTO settings (key, value_json) VALUES ('ctx', '4096');
             INSERT INTO network_log (id, at, host, purpose, method, bytes_in, bytes_out, status)
               VALUES (1, 1, 'huggingface.co', 'Model download', 'GET', 1, 2, 200);
             INSERT INTO presets (id, name, system_prompt, params_json, builtin)
               VALUES (1, 'Mine', 'Be brief.', '{\"temperature\":0.3}', 0),
                      (2, 'Balanced', 'Mine too.', '{}', 0),
                      (3, 'Mine', 'Twin.', '{}', 0),
                      (4, 'Balanced (Plan 1 id 2)', 'Odd name.', '{}', 0);",
        )
        .unwrap();
    }

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn plan1_database_migrates_without_loss() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        plan1_database(d.path(), &k);
        let s = open(d.path(), &k);

        // Every row survived, byte for byte.
        assert_eq!(count(&s, "SELECT count(*) FROM conversations"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM messages"), 4);
        assert_eq!(count(&s, "SELECT count(*) FROM attachments"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM condensations"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM models"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM settings"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM network_log"), 1);
        let (title, model, preset, leaf, pinned, updated): (String, i64, Option<i64>, i64, i64, i64) = s
            .conn()
            .query_row(
                "SELECT title, model_id, preset_id, active_leaf_id, pinned, updated_at FROM conversations WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(
            (title.as_str(), model, preset, leaf, pinned, updated),
            ("Old page", 5, None, 3, 1, 20)
        );
        let m2 = get_message(&s, MessageId(2)).unwrap();
        assert_eq!(m2.content, "zebra answer");
        assert_eq!(m2.status, MessageStatus::Stopped);
        assert_eq!(m2.parent_id, Some(MessageId(1)));
        assert_eq!(m2.token_count, Some(6));
        assert_eq!(
            attachments_for(&s, MessageId(1)).unwrap()[0].extracted_text,
            "file text"
        );
        assert_eq!(
            condensations_for(&s, ConversationId(1)).unwrap()[0].summary,
            "a summary"
        );
        assert_eq!(
            crate::store::models::list_installed(&s).unwrap()[0].last_used,
            Some(2)
        );

        // The new columns have their defaults.
        let choice = get_engine_choice(&s, ConversationId(1)).unwrap();
        assert_eq!(choice.model_kind, ModelKind::Local);
        assert_eq!(choice.remote_engine_id, None);
        assert_eq!(choice.remote_model, None);
        assert_eq!((choice.model_id, choice.preset_id), (Some(5), None));
        assert_eq!(
            count(&s, "SELECT count(*) FROM messages WHERE marker IS NOT NULL"),
            0
        );
        assert_eq!(count(&s, "SELECT count(*) FROM remote_engines"), 0);

        // Search still finds the old text.
        assert_eq!(list_conversations(&s, Some("zebra")).unwrap().len(), 1);
        // A preset a user made in Plan 1 is kept next to the built-ins.
        let (prompt, builtin): (String, i64) = s
            .conn()
            .query_row(
                "SELECT system_prompt, builtin FROM presets WHERE name = 'Mine'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((prompt.as_str(), builtin), ("Be brief.", 0));
        // Clashing names were renamed, not lost, and none collided.
        let names: Vec<String> = s
            .conn()
            .prepare("SELECT name FROM presets WHERE builtin = 0 ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            names,
            vec![
                "Mine",
                "Balanced (Plan 1 id 2)",
                "Mine (Plan 1 id 3)",
                "Balanced (Plan 1 id 2) (Plan 1 id 4)",
            ]
        );
        // The migration is complete: the latest version, no leftover table.
        assert_eq!(count(&s, "PRAGMA user_version"), 14);
        assert_eq!(
            count(
                &s,
                "SELECT count(*) FROM sqlite_master WHERE name = 'presets_plan1'"
            ),
            0
        );
        assert_eq!(
            count(
                &s,
                "SELECT count(*) FROM conversations WHERE preset_id IS NOT NULL"
            ),
            0
        );
        assert_eq!(
            count(&s, "SELECT count(*) FROM presets WHERE builtin = 1"),
            3
        );
    }

    /// A notebook as v0.1.0 (the first public release) left it: migrations
    /// 001 to 010, with the features of that version in use.
    fn v0_1_0_database(dir: &Path, keys: &MemoryKeySource) {
        let key = DbKey::generate().unwrap();
        keys.store(&key).unwrap();
        let mut conn = Connection::open(dir.join(DB_FILE)).unwrap();
        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key.to_hex()))
            .unwrap();
        Migrations::new(vec![
            M::up(include_str!("migrations/001_init.sql")),
            M::up(include_str!("migrations/002_library_presets_remote.sql")),
            M::up(include_str!("migrations/003_models_autoincrement.sql")),
            M::up(include_str!("migrations/004_compare.sql")),
            M::up(include_str!("migrations/005_reasoning.sql")),
            M::up(include_str!("migrations/006_about_facts.sql")),
            M::up(include_str!("migrations/007_projects.sql")),
            M::up(include_str!("migrations/008_project_index.sql")),
            M::up(include_str!("migrations/009_chunk_vectors.sql")),
            M::up(include_str!("migrations/010_message_sources.sql")),
        ])
        .to_latest(&mut conn)
        .unwrap();
        conn.execute_batch(
            "INSERT INTO projects (id, name, instructions, folder, created_at, indexed_at)
               VALUES (1, 'Boat', 'Be brief.', 'C:/boat', 1, 2);
             INSERT INTO project_files (id, project_id, rel_path, size, mtime, status)
               VALUES (1, 1, 'budget.txt', 40, 3, 'ok');
             INSERT INTO chunks (id, file_id, ord, start_line, text)
               VALUES (1, 1, 0, 1, 'the mainsail costs 400'), (2, 1, 1, 9, 'varnish and rope');
             INSERT INTO chunk_vectors (chunk_id, vec) VALUES (1, zeroblob(1024));
             INSERT INTO conversations (id, title, created_at, updated_at, active_leaf_id, project_id)
               VALUES (1, 'Sail money', 10, 20, 2, 1);
             INSERT INTO messages (id, conversation_id, parent_id, role, content, status, created_at, reasoning, thought_ms)
               VALUES (1, 1, NULL, 'user', 'what does it cost', 'complete', 11, NULL, NULL),
                      (2, 1, 1, 'assistant', 'It costs 400.', 'complete', 12, 'look at the budget', 900);
             INSERT INTO attachments (id, message_id, filename, extracted_text, byte_size)
               VALUES (1, 1, 'notes.txt', 'file text', 9);
             INSERT INTO message_sources (message_id, ord, rel_path, start_line, text)
               VALUES (1, 0, 'budget.txt', 1, 'the mainsail costs 400');
             INSERT INTO about_facts (id, text, created_at) VALUES (1, 'I sail.', 5);
             INSERT INTO settings (key, value_json) VALUES ('ctx', '4096');",
        )
        .unwrap();
    }

    #[test]
    fn v0_1_0_database_upgrades_without_loss() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        v0_1_0_database(d.path(), &k);
        // The second round is the launch after the upgrade.
        for _ in 0..2 {
            let s = open(d.path(), &k);
            assert_eq!(count(&s, "PRAGMA user_version"), 14);
            assert_eq!(
                count(&s, "SELECT count(*) FROM pragma_foreign_key_check"),
                0
            );

            // Each query matches the one row only if every value survived.
            for sql in [
                "SELECT count(*) FROM projects WHERE id = 1 AND name = 'Boat' AND instructions = 'Be brief.'
                   AND folder = 'C:/boat' AND created_at = 1 AND indexed_at = 2",
                "SELECT count(*) FROM project_files WHERE id = 1 AND project_id = 1 AND rel_path = 'budget.txt'
                   AND size = 40 AND mtime = 3 AND status = 'ok' AND note IS NULL",
                "SELECT count(*) FROM chunks WHERE id = 1 AND file_id = 1 AND ord = 0 AND start_line = 1
                   AND text = 'the mainsail costs 400'",
                "SELECT count(*) FROM chunks WHERE id = 2 AND ord = 1 AND start_line = 9 AND text = 'varnish and rope'",
                "SELECT count(*) FROM chunk_vectors WHERE chunk_id = 1 AND vec = zeroblob(1024)",
                "SELECT count(*) FROM conversations WHERE id = 1 AND title = 'Sail money' AND project_id = 1
                   AND active_leaf_id = 2 AND created_at = 10 AND updated_at = 20",
                "SELECT count(*) FROM messages WHERE id = 1 AND role = 'user' AND content = 'what does it cost'
                   AND tool_uses IS NULL",
                "SELECT count(*) FROM messages WHERE id = 2 AND parent_id = 1 AND content = 'It costs 400.'
                   AND reasoning = 'look at the budget' AND thought_ms = 900 AND tool_uses IS NULL",
                "SELECT count(*) FROM attachments WHERE id = 1 AND message_id = 1 AND filename = 'notes.txt'
                   AND extracted_text = 'file text' AND byte_size = 9 AND image IS NULL AND image_tokens IS NULL",
                "SELECT count(*) FROM message_sources WHERE message_id = 1 AND ord = 0
                   AND rel_path = 'budget.txt' AND start_line = 1 AND text = 'the mainsail costs 400'",
                "SELECT count(*) FROM about_facts WHERE id = 1 AND text = 'I sail.' AND created_at = 5",
                "SELECT count(*) FROM settings WHERE key = 'ctx' AND value_json = '4096'",
                "SELECT count(*) FROM chunks_fts WHERE chunks_fts MATCH 'mainsail'",
            ] {
                assert_eq!(count(&s, sql), 1, "{sql}");
            }
            assert_eq!(list_conversations(&s, Some("cost")).unwrap().len(), 1);
            for table in ["mcp_servers", "canvases", "canvas_replies"] {
                assert_eq!(count(&s, &format!("SELECT count(*) FROM {table}")), 0);
            }
        }
    }

    #[test]
    fn migration_003_keeps_model_ids_and_never_reuses_them() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        plan1_database(d.path(), &k);
        let s = open(d.path(), &k);
        // The Plan 1 row kept its id (5) and every column.
        let all = crate::store::models::list_installed(&s).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, 5);
        assert_eq!(
            (
                all[0].repo.as_str(),
                all[0].file.as_str(),
                all[0].size_bytes
            ),
            ("org/repo", "m.gguf", 100)
        );
        assert_eq!(all[0].license.as_deref(), Some("mit"));
        assert_eq!(all[0].path, "models/m.gguf");
        assert_eq!((all[0].installed_at, all[0].last_used), (1, Some(2)));
        // The counter starts at the highest existing id.
        assert_eq!(
            count(&s, "SELECT seq FROM sqlite_sequence WHERE name = 'models'"),
            5
        );
        // Deleting the newest and installing another gives a new id, so a
        // page that pointed at id 5 never resolves to the new model.
        crate::store::models::remove_installed(&s, 5).unwrap();
        let mut m = all[0].clone();
        m.id = 0;
        let new = crate::store::models::register_installed(&s, m).unwrap();
        assert!(new > 5, "{new}");
        // Rebuilt by hand: no old table is left and the version is 3.
        assert_eq!(
            count(
                &s,
                "SELECT count(*) FROM sqlite_master WHERE name = 'models_old'"
            ),
            0
        );
        migrations().to_latest(&mut s.conn()).unwrap();
        assert_eq!(count(&s, "SELECT count(*) FROM models"), 1);
    }

    #[test]
    fn builtin_presets_seeded_once() {
        let d = tempdir().unwrap();
        let k = MemoryKeySource::default();
        drop(open(d.path(), &k));
        // Reopening migrates again; so does running the migrations by hand.
        drop(open(d.path(), &k));
        let s = open(d.path(), &k);
        migrations().to_latest(&mut s.conn()).unwrap();
        assert_eq!(
            count(&s, "SELECT count(*) FROM presets WHERE builtin = 1"),
            3
        );
        assert_eq!(count(&s, "SELECT count(*) FROM presets"), 3);
        let row = |name: &str| -> (f64, f64) {
            s.conn()
                .query_row(
                    "SELECT temperature, top_p FROM presets WHERE name = ?1",
                    [name],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        };
        assert_eq!(row("Balanced"), (0.7, 0.9));
        assert_eq!(row("Precise"), (0.2, 0.8));
        assert_eq!(row("Creative"), (1.0, 0.95));
    }

    #[test]
    fn seeded_values_are_inside_the_allowed_ranges() {
        let (_d, _k, s) = fresh();
        let bad = count(
            &s,
            "SELECT count(*) FROM presets WHERE NOT (
                temperature BETWEEN 0 AND 2 AND top_p BETWEEN 0 AND 1
                AND (top_k IS NULL OR top_k BETWEEN 0 AND 200)
                AND (min_p IS NULL OR min_p BETWEEN 0 AND 1)
                AND (repeat_penalty IS NULL OR repeat_penalty BETWEEN 1 AND 2)
                AND (max_tokens IS NULL OR max_tokens >= 16)
                AND (context_size IS NULL OR context_size BETWEEN 512 AND 131072))",
        );
        assert_eq!(bad, 0);
    }

    #[test]
    fn deleting_remote_engine_nulls_page_reference() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        s.conn()
            .execute(
                "INSERT INTO remote_engines (id, label, url, secret, created_at) VALUES (1, 'Home', 'https://x.test', 'abc', 1)",
                [],
            )
            .unwrap();
        set_engine_choice(
            &s,
            c,
            &EngineChoice {
                model_kind: ModelKind::Remote,
                model_id: None,
                remote_engine_id: Some(1),
                remote_model: Some("qwen".into()),
                preset_id: None,
            },
        )
        .unwrap();
        assert_eq!(get_engine_choice(&s, c).unwrap().remote_engine_id, Some(1));
        s.conn()
            .execute("DELETE FROM remote_engines WHERE id = 1", [])
            .unwrap();
        let after = get_engine_choice(&s, c).unwrap();
        assert_eq!(after.remote_engine_id, None);
        // The page itself survives, and still says it was a remote page.
        assert_eq!(after.model_kind, ModelKind::Remote);
        assert_eq!(after.remote_model.as_deref(), Some("qwen"));
        assert_eq!(list_conversations(&s, None).unwrap().len(), 1);
    }

    #[test]
    fn model_kind_only_accepts_local_or_remote() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let r = s.conn().execute(
            "UPDATE conversations SET model_kind = 'cloud' WHERE id = ?1",
            [c.0],
        );
        assert!(r.is_err());
    }

    fn exchange(s: &Store, c: ConversationId) -> (MessageId, MessageId) {
        let (u, a) = insert_exchange(
            s,
            Some(NewMessage::user(c, None, "hello")),
            NewMessage {
                role: Role::Assistant,
                ..NewMessage::user(c, None, "hi there")
            },
        )
        .unwrap();
        (u.unwrap(), a)
    }

    fn a_marker() -> SwitchMarker {
        SwitchMarker {
            switch: "model".into(),
            to: "Qwen3.5 9B".into(),
            place: "remote".into(),
        }
    }

    #[test]
    fn marker_rows_stay_out_of_search() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let (_, a) = exchange(&s, c);
        let k = insert_switch_marker(&s, c, &a_marker()).unwrap().unwrap();
        assert_eq!(get_message(&s, k).unwrap().parent_id, Some(a));
        assert_eq!(get_conversation(&s, c).unwrap().active_leaf_id, Some(k));
        // Neither the fixed text nor the model name is searchable...
        assert_eq!(count(&s, "SELECT count(*) FROM messages_fts"), 2);
        assert!(list_conversations(&s, Some("switched")).unwrap().is_empty());
        assert!(list_conversations(&s, Some("Qwen3")).unwrap().is_empty());
        // ...even if the marker row's text is edited later.
        update_message_content(&s, k, "zebra", MessageStatus::Complete).unwrap();
        assert!(list_conversations(&s, Some("zebra")).unwrap().is_empty());
        assert_eq!(count(&s, "SELECT count(*) FROM messages_fts"), 2);
        // Ordinary messages are still found.
        assert_eq!(list_conversations(&s, Some("hello")).unwrap().len(), 1);
    }

    #[test]
    fn no_marker_on_an_empty_page() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        assert_eq!(insert_switch_marker(&s, c, &a_marker()).unwrap(), None);
        assert!(matches!(
            insert_switch_marker(&s, ConversationId(99), &a_marker()),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn marker_json_has_the_documented_shape() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        exchange(&s, c);
        let k = insert_switch_marker(&s, c, &a_marker()).unwrap().unwrap();
        let row = get_message(&s, k).unwrap();
        assert_eq!(row.role, Role::System);
        assert_eq!(row.content, MARKER_CONTENT);
        assert_eq!(
            row.marker.as_deref(),
            Some(r#"{"switch":"model","to":"Qwen3.5 9B","where":"remote"}"#)
        );
        assert_eq!(row.switch_marker(), Some(a_marker()));
    }
}
