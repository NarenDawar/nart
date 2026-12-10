//! The optional faster engine for NVIDIA cards (the CUDA build of
//! llama-server): its Settings row, download, removal and "try it again".
//! Fetching and unpacking live in `engine::builds`; choosing it at launch,
//! and falling back when it fails, in `engine::sidecar`.

use crate::AppState;
use crate::engine::builds;
use crate::error::{AppError, Result};
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

pub const MSG_NO_NVIDIA: &str =
    "This PC has no NVIDIA graphics card, so the faster engine would not help.";
pub const MSG_DOWNLOADING: &str = "The faster engine is already downloading.";
pub const MSG_BUSY: &str = "Wait for the reply to finish, then try again.";

/// What the Settings row shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FasterEngineView {
    /// The PC has an NVIDIA card; the row is shown only then.
    pub available: bool,
    pub installed: bool,
    pub downloading: bool,
    /// Download size of both parts.
    pub size_bytes: u64,
    /// It failed to start here, so the standard engine is used.
    pub failed: bool,
    /// The loaded engine is this one.
    pub running: bool,
}

/// The `engine://download` event, while the faster engine downloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FasterEngineProgress {
    pub downloaded: u64,
    pub total: u64,
}

impl tauri_specta::Event for FasterEngineProgress {
    const NAME: &'static str = "engine://download";
}

async fn nvidia_present(state: &AppState) -> Result<bool> {
    let dir = state.models_dir()?;
    let hw = tauri::async_runtime::spawn_blocking(move || crate::hardware::detect(&dir))
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
    Ok(crate::engine::sidecar::has_nvidia(&hw))
}

fn downloading(state: &AppState) -> bool {
    state
        .engine_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| !t.is_cancelled())
}

async fn view(state: &AppState) -> Result<FasterEngineView> {
    let store = state.store()?;
    let dir = builds::cuda_dir(state.data_dir()?);
    Ok(FasterEngineView {
        available: nvidia_present(state).await?,
        installed: builds::cuda_installed(&dir).is_some(),
        downloading: downloading(state),
        size_bytes: builds::download_bytes(&builds::cuda_lock()),
        failed: crate::commands::settings::engine_cuda_failed(&store),
        running: state.engine_on_cuda.load(Ordering::SeqCst),
    })
}

/// Stops the local engine when nothing is being written, so the next reply
/// starts the engine again and picks the build fresh. Refused while a reply
/// or comparison is being written.
async fn restart_engine_when_idle(state: &AppState) -> Result<()> {
    state
        .router
        .while_unloaded(None, MSG_BUSY, || Ok(()))
        .await
        .map(|_| ())
}

#[tauri::command]
#[specta::specta]
pub async fn faster_engine_status(state: State<'_, AppState>) -> Result<FasterEngineView> {
    view(&state).await
}

/// Downloads and unpacks the faster engine, then switches to it from the
/// next reply. Pausing (`cancel_faster_engine_download`) keeps what was
/// downloaded so far.
#[tauri::command]
#[specta::specta]
pub async fn download_faster_engine(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<FasterEngineView> {
    if !nvidia_present(&state).await? {
        return Err(AppError::Invalid(MSG_NO_NVIDIA.into()));
    }
    let cancel = {
        let mut slot = state
            .engine_download
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|t| !t.is_cancelled()) {
            return Err(AppError::Invalid(MSG_DOWNLOADING.into()));
        }
        let t = CancellationToken::new();
        *slot = Some(t.clone());
        t
    };
    let door = state.door()?;
    let dir = builds::cuda_dir(state.data_dir()?);
    let result = builds::fetch(
        &door,
        &builds::cuda_lock(),
        &dir,
        None,
        |downloaded, total| {
            let _ = app.emit(
                <FasterEngineProgress as tauri_specta::Event>::NAME,
                FasterEngineProgress { downloaded, total },
            );
        },
        cancel.clone(),
    )
    .await;
    {
        let st = app.state::<AppState>();
        let mut slot = st.engine_download.lock().unwrap_or_else(|e| e.into_inner());
        // Leave a newer download (started after this one was paused) alone.
        let newer = cancel.is_cancelled() && slot.as_ref().is_some_and(|t| !t.is_cancelled());
        if !newer {
            *slot = None;
        }
    }
    result?;
    crate::commands::settings::clear_engine_cuda_failed(&*state.store()?)?;
    // Switch now if nothing is being written; otherwise from the next launch.
    if let Err(e) = restart_engine_when_idle(&state).await {
        crate::log_info!("faster engine installed; it starts with the next engine start ({e})");
    }
    view(&state).await
}

/// Pauses the download. Starting it again resumes from where it stopped.
#[tauri::command]
#[specta::specta]
pub fn cancel_faster_engine_download(state: State<'_, AppState>) {
    if let Some(t) = state
        .engine_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        t.cancel();
    }
}

/// Deletes the faster engine. If it is the one running, the engine stops
/// first (refused while a reply is being written) and the next reply uses
/// the standard one.
#[tauri::command]
#[specta::specta]
pub async fn remove_faster_engine(state: State<'_, AppState>) -> Result<FasterEngineView> {
    if downloading(&state) {
        return Err(AppError::Invalid(MSG_DOWNLOADING.into()));
    }
    let dir = builds::cuda_dir(state.data_dir()?);
    let running = state.engine_on_cuda.load(Ordering::SeqCst);
    let remove = move || -> Result<()> {
        for d in [
            dir.clone(),
            dir.with_extension("download"),
            dir.with_extension("staging"),
        ] {
            if d.exists() {
                std::fs::remove_dir_all(&d)?;
            }
        }
        Ok(())
    };
    if running {
        state.router.while_unloaded(None, MSG_BUSY, remove).await?;
        state.engine_on_cuda.store(false, Ordering::SeqCst);
    } else {
        tauri::async_runtime::spawn_blocking(remove)
            .await
            .map_err(|e| AppError::Io(e.to_string()))??;
    }
    view(&state).await
}

/// "Try it again" after a failed start: forgets the failure and restarts
/// the engine when idle, so the next reply tries the faster engine once more.
#[tauri::command]
#[specta::specta]
pub async fn retry_faster_engine(state: State<'_, AppState>) -> Result<FasterEngineView> {
    crate::commands::settings::clear_engine_cuda_failed(&*state.store()?)?;
    if let Err(e) = restart_engine_when_idle(&state).await {
        crate::log_info!("faster engine retry waits for the next engine start ({e})");
    }
    view(&state).await
}
