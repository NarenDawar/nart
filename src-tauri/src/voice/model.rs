//! The speech model that turns recorded voice into text.
//!
//! It is not a chat model: it never runs in the models table and is not in
//! `catalog/models.json`. It lives beside the chat models and is used only
//! through the in-process Whisper transcriber.

use std::path::{Path, PathBuf};

pub const FILE: &str = "ggml-base-q5_1.bin";
pub const URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin";
pub const SHA256: &str = "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898";
pub const SIZE_BYTES: u64 = 59_707_625;
pub const LICENSE: &str = "MIT";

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
        assert_eq!(LICENSE, "MIT");
    }
}
