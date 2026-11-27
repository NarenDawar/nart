use serde::{Serialize, Serializer};

/// Error type returned by every Tauri command. Serializes as `{ kind, message }`.
/// Later tasks add their own variants.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// The database could not be read or written (includes a wrong key).
    #[error("The notebook database could not be opened or written: {0}")]
    Database(String),
    /// The operating system credential store refused a request.
    #[error("The Windows credential store could not be reached: {0}")]
    KeyStore(String),
    /// A file or folder operation failed.
    #[error("A file operation failed: {0}")]
    Io(String),
    /// A stored value could not be converted.
    #[error("Stored data was not in the expected format: {0}")]
    Data(String),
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
    /// A request to the running model engine failed.
    #[error("{0}")]
    Engine(String),
    /// Condensing was asked for but there is not enough earlier conversation
    /// (or no room for the summary request itself).
    #[error("{0}")]
    CannotCondense(CondenseReason),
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
                "There is not enough earlier conversation to condense. Start a new chat, or delete some messages to free up memory."
            }
            CondenseReason::TooLong => {
                "The earlier conversation is too long to summarize in one go. Start a new chat, or delete some of the older messages to free up memory."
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
            AppError::Network(_) => "network",
            AppError::ChecksumMismatch => "checksum_mismatch",
            AppError::DiskFull(_) => "disk_full",
            AppError::Cancelled => "cancelled",
            AppError::NotFound => "not_found",
            AppError::EngineUnavailable(_) => "engine_unavailable",
            AppError::Engine(_) => "engine",
            AppError::CannotCondense(_) => "cannot_condense",
        }
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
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
        AppError::Data(e.to_string())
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
}
