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

/// Hands msedgedriver's browser arguments to the app's webviews. The driver
/// puts them, the remote debugging port among them, in
/// `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`, but WebView2 does not always read
/// that variable when the app passes arguments of its own, as wry always
/// does (it does not on the GitHub Windows runners). Without the port the
/// driver never finds the webview and no end-to-end session starts.
pub fn pass_driver_browser_args(config: &mut tauri::Config) {
    let Ok(args) = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") else {
        return;
    };
    if args.trim().is_empty() {
        return;
    }
    for window in &mut config.app.windows {
        window.additional_browser_args = Some(args.clone());
    }
}

/// Why a debug launch must not go on, or `None` when it is safe. A test seam
/// that swaps the key or the catalog without a dev data folder, or a dev data
/// folder that is the real one, would open the real notebook.
pub fn isolation_error(
    dev_dir: Option<&Path>,
    key_set: bool,
    catalog_set: bool,
    real_dir: &Path,
) -> Option<String> {
    let Some(dir) = dev_dir else {
        return (key_set || catalog_set).then(|| {
            concat!(
                "MOSS_DEV_KEY or MOSS_CATALOG_OVERRIDE is set without MOSS_DEV_DATA_DIR. ",
                "Refusing to start so the real notebook is not opened. ",
                "Set MOSS_DEV_DATA_DIR to a temporary folder."
            )
            .to_string()
        });
    };
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    (norm(dir) == norm(real_dir)).then(|| {
        format!(
            "MOSS_DEV_DATA_DIR points at the real data folder ({}). Refusing to start. Use a temporary folder.",
            real_dir.display()
        )
    })
}

/// Checks the environment of this debug launch; the caller exits on `Err`.
pub fn guard(real_dir: &Path) -> std::result::Result<(), String> {
    let dir = std::env::var_os("MOSS_DEV_DATA_DIR").map(PathBuf::from);
    match isolation_error(
        dir.as_deref(),
        std::env::var_os("MOSS_DEV_KEY").is_some(),
        std::env::var_os("MOSS_CATALOG_OVERRIDE").is_some(),
        real_dir,
    ) {
        Some(m) => Err(m),
        None => Ok(()),
    }
}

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
    crate::log_info!("dev: data folder {}", dir.display());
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
        crate::log_error!(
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
        crate::log_info!(
            "dev: starting {} with a {ctx} token context",
            path.display()
        );
        let state = app.state::<AppState>();
        match Supervisor::start(&app, &path, None, ctx, DEFAULT_GPU_LAYERS, false).await {
            Ok(sup) => {
                state.router.install_pinned(std::sync::Arc::new(sup), false);
                crate::log_info!("dev: model ready");
            }
            Err(e) => {
                crate::log_error!("dev: model failed to start: {e:?}");
                state.engine_slot.set(EnginePhase::failed(&e));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_seams_without_a_dev_folder_and_the_real_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("localchat");
        std::fs::create_dir(&real).unwrap();
        let other = tmp.path().join("temp-run");
        // Nothing set: the normal debug launch is fine.
        assert!(isolation_error(None, false, false, &real).is_none());
        // Key or catalog seam without a dev folder: refused.
        assert!(isolation_error(None, true, false, &real).is_some());
        assert!(isolation_error(None, false, true, &real).is_some());
        // A separate dev folder is fine.
        assert!(isolation_error(Some(&other), true, true, &real).is_none());
        // The real folder, spelled several ways, is refused.
        assert!(isolation_error(Some(&real), true, true, &real).is_some());
        let slashed = PathBuf::from(format!("{}{}", real.display(), std::path::MAIN_SEPARATOR));
        assert!(isolation_error(Some(&slashed), false, false, &real).is_some());
        let upper = PathBuf::from(real.display().to_string().to_uppercase());
        assert!(isolation_error(Some(&upper), false, false, &real).is_some());
        let dotted = real.join("..").join("localchat");
        assert!(isolation_error(Some(&dotted), false, false, &real).is_some());
    }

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
