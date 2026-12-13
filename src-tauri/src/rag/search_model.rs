//! The small embedding model that gives chunks their meaning vectors.
//!
//! It is not a chat model: it never runs in the models table and is not in
//! `catalog/models.json`. It lives beside the chat models and is used only
//! through the embedding server.

use std::path::{Path, PathBuf};

pub const FILE: &str = "Qwen3-Embedding-0.6B-Q8_0.gguf";
pub const URL: &str = "https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF/resolve/370f27d7550e0def9b39c1f16d3fbaa13aa67728/Qwen3-Embedding-0.6B-Q8_0.gguf";
pub const SHA256: &str = "06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439";
pub const SIZE_BYTES: u64 = 639_150_592;
pub const LICENSE: &str = "Apache-2.0";

/// What each search question is prefixed with (Qwen3-Embedding's instruction
/// format). Folder text is embedded as is.
pub const QUERY_PREFIX: &str =
    "Instruct: Given a question, retrieve passages from the user's files that answer it\nQuery: ";

/// Texts per embedding request.
pub const BATCH: usize = 16;

/// Where the model file lives.
pub fn path(models_dir: &Path) -> PathBuf {
    models_dir.join(FILE)
}

/// Whether the model file is present at its full size.
pub fn installed(models_dir: &Path) -> bool {
    path(models_dir)
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == SIZE_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_needs_the_exact_size() {
        let d = tempfile::tempdir().unwrap();
        assert!(!installed(d.path()));
        std::fs::write(path(d.path()), b"not the model").unwrap();
        assert!(!installed(d.path()), "a wrong-sized file is not installed");
    }

    #[test]
    fn the_file_lives_beside_the_chat_models() {
        assert_eq!(path(Path::new("models")), Path::new("models").join(FILE));
        assert_eq!(LICENSE, "Apache-2.0");
    }
}
