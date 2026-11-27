//! Debug builds only: start a model at launch from environment variables, so
//! the chat view can be tried before the first-run flow exists (Task 12).
//!
//! - `MOSS_DEV_MODEL`: path to a GGUF file.
//! - `MOSS_DEV_CTX`: context size (default 4096), for example 2048 to try condensing.
//!
//! This module is compiled out of release builds (`cfg(debug_assertions)`).

use crate::AppState;
use crate::engine::sidecar::{DEFAULT_GPU_LAYERS, Supervisor};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

const DEFAULT_DEV_CTX: u32 = 4096;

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
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        eprintln!(
            "dev: starting {} with a {ctx} token context",
            path.display()
        );
        match Supervisor::start(&app, &path, ctx, DEFAULT_GPU_LAYERS).await {
            Ok(sup) => {
                app.state::<AppState>().set_supervisor(Some(Arc::new(sup)));
                eprintln!("dev: model ready");
            }
            Err(e) => eprintln!("dev: model failed to start: {e}"),
        }
    });
}
