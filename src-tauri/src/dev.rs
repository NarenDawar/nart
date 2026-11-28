//! Debug builds only: test seams that are compiled out of release builds
//! (`cfg(debug_assertions)`).
//!
//! - `MOSS_DEV_MODEL`: path to a GGUF file, started at launch so the chat
//!   view can be tried without going through first run. While it is set the
//!   app counts as set up.
//! - `MOSS_DEV_CTX`: context size for that model (default 4096), for example
//!   2048 to try condensing.
//! - `MOSS_DEV_DATA_DIR`: use this folder instead of the real data folder.
//! - `MOSS_DEV_KEY=memory`: keep the database key in memory only, never in
//!   the Windows Credential Manager. The key is gone when the app exits, so
//!   the next launch with the same folder shows the key-missing screen.
//! - `MOSS_DEV_KEY=file`: keep the key in a file next to the dev data folder
//!   (`<folder>.devkey`) so a restart finds it again. For the end-to-end
//!   tests, which restart the app. Never the Credential Manager.

use crate::commands::first_run::EnginePhase;
use crate::engine::sidecar::{DEFAULT_GPU_LAYERS, Supervisor};
use crate::error::{AppError, Result};
use crate::store::key::{DbKey, KeySource, MemoryKeySource};
use crate::{AppState, SharedKeys};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager};

const DEFAULT_DEV_CTX: u32 = 4096;

/// The data folder and key source from `MOSS_DEV_DATA_DIR` / `MOSS_DEV_KEY`,
/// or `None` to use the real ones. The key choice applies only together with
/// a dev data folder, so the real database is never paired with a memory key.
pub fn location() -> Option<(PathBuf, SharedKeys)> {
    let dir = PathBuf::from(std::env::var_os("MOSS_DEV_DATA_DIR")?);
    let keys: SharedKeys = match std::env::var("MOSS_DEV_KEY").as_deref() {
        Ok("memory") => Arc::new(MemoryKeySource::default()),
        Ok("file") => Arc::new(FileKeySource::beside(&dir)),
        _ => Arc::new(crate::store::key::KeyringSource),
    };
    eprintln!("dev: data folder {}", dir.display());
    Some((dir, keys))
}

/// A key kept in a plain file, for tests that restart the app.
pub struct FileKeySource(PathBuf);

impl FileKeySource {
    /// `<dir>.devkey`, a sibling of the data folder, so deleting or copying
    /// the folder leaves the key behind like the real credential store does.
    pub fn beside(dir: &Path) -> Self {
        let mut name = dir.file_name().unwrap_or_default().to_os_string();
        name.push(".devkey");
        Self(dir.with_file_name(name))
    }
}

impl KeySource for FileKeySource {
    fn load(&self) -> Result<Option<DbKey>> {
        match std::fs::read_to_string(&self.0) {
            Ok(s) => Ok(Some(DbKey::from_hex(&s)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(AppError::KeyStore(e.to_string())),
        }
    }

    fn store(&self, k: &DbKey) -> Result<()> {
        std::fs::write(&self.0, k.to_hex()).map_err(|e| AppError::KeyStore(e.to_string()))
    }

    fn delete(&self) -> Result<()> {
        match std::fs::remove_file(&self.0) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::KeyStore(e.to_string())),
        }
    }
}

pub fn start_dev_model(app: &AppHandle) {
    let Some(path) = std::env::var_os("MOSS_DEV_MODEL").map(PathBuf::from) else {
        return;
    };
    if !path.is_file() {
        eprintln!(
            "MOSS_DEV_MODEL does not point at a file: {}",
            path.display()
        );
        return;
    }
    let ctx = std::env::var("MOSS_DEV_CTX")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&c| c >= 512)
        .unwrap_or(DEFAULT_DEV_CTX);
    let state = app.state::<AppState>();
    state.dev_model.store(true, Ordering::SeqCst);
    state.engine_slot.set(EnginePhase::Starting);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        eprintln!(
            "dev: starting {} with a {ctx} token context",
            path.display()
        );
        let state = app.state::<AppState>();
        match Supervisor::start(&app, &path, ctx, DEFAULT_GPU_LAYERS).await {
            Ok(sup) => {
                state.set_supervisor(Some(Arc::new(sup)));
                state
                    .engine_slot
                    .set(EnginePhase::Ready { cpu_only: false });
                eprintln!("dev: model ready");
            }
            Err(e) => {
                eprintln!("dev: model failed to start: {e}");
                state.engine_slot.set(EnginePhase::failed(&e));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_key_survives_a_new_source_and_sits_beside_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        let a = FileKeySource::beside(&dir);
        assert!(a.load().unwrap().is_none());
        let k = DbKey::generate().unwrap();
        a.store(&k).unwrap();
        // A second source (a restarted app) finds the same key.
        assert!(FileKeySource::beside(&dir).load().unwrap().unwrap() == k);
        assert!(tmp.path().join("data.devkey").is_file());
        a.delete().unwrap();
        assert!(a.load().unwrap().is_none());
        a.delete().unwrap();
    }
}
