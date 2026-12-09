use serde::{Serialize, Serializer};

/// The wire shape of `AppError`, for the TypeScript bindings.
#[derive(Serialize, specta::Type)]
pub struct AppErrorShape {
    pub kind: String,
    pub message: String,
}

/// Shown for `AppError::Database`.
pub const MSG_DATABASE: &str = "Your notebook could not be read or saved just now. Try again in a moment. If it keeps happening, close the app and open it again.";
/// Shown for `AppError::KeyStore`.
pub const MSG_KEY_STORE: &str = "Windows would not hand over the key to your notebook just now. Try again in a moment. If it keeps happening, restart the computer.";
/// Shown for `AppError::Io`.
pub const MSG_IO: &str = "A file on this computer could not be read or saved. Check that the drive has free space and is not read-only, then try again.";
/// Shown for `AppError::Data`.
pub const MSG_DATA: &str =
    "Part of your notebook could not be read. Try again. If it keeps happening, start a new page.";

/// Error type returned by every Tauri command. Serializes as `{ kind, message }`.
///
/// The message is always written for people. `Database`, `KeyStore`, `Io` and
/// `Data` carry the raw cause (SQLite, keyring or OS text) for the log only:
/// their message is one fixed plain sentence per kind, and the cause is
/// written to the log when the error is sent to the window.
#[derive(Debug, thiserror::Error, specta::Type)]
#[specta(type = AppErrorShape)]
pub enum AppError {
    /// The database could not be read or written. The text is the raw cause.
    #[error("{MSG_DATABASE}")]
    Database(String),
    /// The operating system credential store refused a request. The text is the raw cause.
    #[error("{MSG_KEY_STORE}")]
    KeyStore(String),
    /// A file or folder operation failed. The text is the raw cause.
    #[error("{MSG_IO}")]
    Io(String),
    /// A stored value could not be converted. The text is the raw cause.
    #[error("{MSG_DATA}")]
    Data(String),
    /// Something failed and the message, written for people, names the recovery.
    #[error("{0}")]
    Failed(String),
    /// A request to the internet failed or the server answered with an error.
    #[error("{0}")]
    Network(String),
    /// The downloaded file did not match its published checksum.
    #[error("The downloaded file was damaged and has been deleted. Try downloading it again.")]
    ChecksumMismatch,
    /// The drive ran out of space while writing.
    #[error("There is not enough free space on this drive. {0}")]
    DiskFull(String),
    /// The user stopped the operation; any partial progress is kept.
    #[error("Stopped. Your progress is kept and can be resumed.")]
    Cancelled,
    /// The requested row does not exist.
    #[error("That item no longer exists.")]
    NotFound,
    /// The model engine is not running: it could not start, or it stopped
    /// and could not be restarted. The message names the recovery.
    #[error("{0}")]
    EngineUnavailable(String),
    /// The engine program is missing or Windows refused to run it, which
    /// almost always means antivirus software quarantined or blocked it.
    #[error("{0}")]
    EngineBlocked(String),
    /// A request to the running model engine failed.
    #[error("{0}")]
    Engine(String),
    /// Condensing was asked for but there is not enough earlier conversation
    /// (or no room for the summary request itself).
    #[error("{0}")]
    CannotCondense(CondenseReason),
    /// The new message (or a reply to it) can never fit the model's memory.
    /// Refused before anything is saved or sent.
    #[error(
        "This message is too long for the model's memory: it needs about {needed} tokens and only about {available} fit. Shorten it or split it into smaller parts."
    )]
    TooBig { needed: u32, available: u32 },
    /// A reply is already being written on this page.
    #[error(
        "A reply is still being written on this page. Wait for it to finish, or stop it first."
    )]
    Busy,
    /// A file cannot be attached (binary, too large, unreadable PDF). The
    /// message names the file and what to do instead.
    #[error("{0}")]
    UnsupportedFile(String),
    /// Delete all data stopped part way: the old database is gone or cannot
    /// be trusted, and a new one could not be started. The message says so.
    #[error("{0}")]
    Wiped(String),
    /// The request itself is not valid (empty message, wrong kind of message, ...).
    /// The message says what to change.
    #[error("{0}")]
    Invalid(String),
}

/// Why condensing was not possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondenseReason {
    /// Too few earlier messages to replace.
    NotEnough,
    /// The earlier conversation cannot be summarized in one request.
    TooLong,
}

impl std::fmt::Display for CondenseReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CondenseReason::NotEnough => {
                "There is not enough earlier writing on this page to condense. Start a new page to keep going."
            }
            CondenseReason::TooLong => {
                "The earlier part of this page is too long to summarize in one go. Start a new page to keep going."
            }
        })
    }
}

impl AppError {
    pub fn kind(&self) -> &'static str {
        match self {
            AppError::Database(_) => "database",
            AppError::KeyStore(_) => "key_store",
            AppError::Io(_) => "io",
            AppError::Data(_) => "data",
            AppError::Failed(_) => "failed",
            AppError::Network(_) => "network",
            AppError::ChecksumMismatch => "checksum_mismatch",
            AppError::DiskFull(_) => "disk_full",
            AppError::Cancelled => "cancelled",
            AppError::NotFound => "not_found",
            AppError::EngineUnavailable(_) => "engine_unavailable",
            AppError::EngineBlocked(_) => "engine_blocked",
            AppError::Engine(_) => "engine",
            AppError::CannotCondense(_) => "cannot_condense",
            AppError::TooBig { .. } => "too_big",
            AppError::Busy => "busy",
            AppError::UnsupportedFile(_) => "unsupported_file",
            AppError::Wiped(_) => "wiped",
            AppError::Invalid(_) => "invalid",
        }
    }

    /// The raw cause kept for the log, for the kinds whose message hides it.
    pub fn log_detail(&self) -> Option<&str> {
        match self {
            AppError::Database(d) | AppError::KeyStore(d) | AppError::Io(d) | AppError::Data(d) => {
                Some(d)
            }
            _ => None,
        }
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if let Some(detail) = self.log_detail() {
            crate::log_error!("{} error: {detail}", self.kind());
        }
        let mut st = s.serialize_struct("AppError", 2)?;
        st.serialize_field("kind", self.kind())?;
        st.serialize_field("message", &self.to_string())?;
        st.end()
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        AppError::Database(e.to_string())
    }
}

impl From<rusqlite_migration::Error> for AppError {
    fn from(e: rusqlite_migration::Error) -> Self {
        AppError::Database(e.to_string())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Io(e.to_string())
    }
}

impl From<keyring::Error> for AppError {
    fn from(e: keyring::Error) -> Self {
        AppError::KeyStore(e.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        // Serde's own text can quote the offending value (which may be a
        // message or a key), and this text reaches the log. Keep only where
        // and what kind of problem it was.
        AppError::Data(format!(
            "invalid data ({:?}) at line {} column {}",
            e.classify(),
            e.line(),
            e.column()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_as_kind_and_message() {
        let v = serde_json::to_value(AppError::NotFound).unwrap();
        assert_eq!(v["kind"], "not_found");
        assert!(v["message"].as_str().unwrap().contains("no longer exists"));
    }

    /// Raw SQLite, keyring and OS text never reaches the window: each of
    /// these kinds shows one plain sentence that names a recovery.
    #[test]
    fn raw_causes_stay_out_of_the_message() {
        let raw = [
            AppError::Database("database is locked".into()),
            AppError::Database("no such table: conversations".into()),
            AppError::KeyStore("Element not found. (os error 1168)".into()),
            AppError::Io("Access is denied. (os error 5)".into()),
            AppError::Data("invalid type: string, expected bool at line 1".into()),
            rusqlite::Error::QueryReturnedNoRows.into(),
            std::io::Error::other("C:\\Users\\x\\secret.txt in use").into(),
        ];
        for e in raw {
            let v = serde_json::to_value(&e).unwrap();
            let m = v["message"].as_str().unwrap();
            assert_eq!(m, e.to_string());
            for bad in [
                "locked",
                "no such",
                "os error",
                "invalid type",
                "\\",
                "rows",
                ":",
            ] {
                assert!(!m.contains(bad), "{m} shows {bad}");
            }
            assert!(m.contains("try again") || m.contains("Try again"), "{m}");
            assert!(e.log_detail().is_some_and(|d| !d.is_empty()));
        }
        // A message written for people is shown as it is.
        let plain = AppError::Failed("The export did not finish. Try again.".into());
        assert_eq!(plain.to_string(), "The export did not finish. Try again.");
        assert_eq!(plain.log_detail(), None);
    }
}
