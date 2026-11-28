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

use crate::commands::first_run::EnginePhase;
use crate::engine::sidecar::{DEFAULT_GPU_LAYERS, Supervisor};
use crate::store::key::MemoryKeySource;
use crate::{AppState, SharedKeys};
use std::path::PathBuf;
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
        _ => Arc::new(crate::store::key::KeyringSource),
    };
    eprintln!("dev: data folder {}", dir.display());
    Some((dir, keys))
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
