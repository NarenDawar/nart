//! The picture add-on of a model (llama.cpp `mmproj`): its status, download
//! and cancel. The add-on is saved beside the model file; when it is there,
//! the engine starts with it.

use crate::AppState;
use crate::commands::first_run::{DownloadState, download_error_text};
use crate::error::{AppError, Result};
use crate::net::Purpose;
use crate::net::download::{DownloadProgress, download_file, human_bytes};
use serde::Serialize;
use std::path::Path;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;

/// Free space kept on top of the file itself, so the drive is not filled to
/// the last byte.
const DISK_MARGIN: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PictureAddonStatus {
    pub model_id: i64,
    pub model_name: String,
    /// The model can see pictures once its add-on is on this computer.
    pub sees_pictures: bool,
    /// The add-on is on this computer.
    pub ready: bool,
    pub size_bytes: Option<u64>,
    pub downloading: bool,
}

/// The `pictures://addon-download` event.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PictureAddonDownload {
    pub model_id: i64,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    pub state: DownloadState,
    pub message: Option<String>,
}

impl tauri_specta::Event for PictureAddonDownload {
    const NAME: &'static str = "pictures://addon-download";
}

fn downloading(state: &AppState) -> bool {
    state
        .picture_addon_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| !t.is_cancelled())
}

/// Whether the model has an add-on, whether it is on disk, and whether it is
/// downloading now.
#[tauri::command]
#[specta::specta]
pub fn picture_addon_status(
    state: State<'_, AppState>,
    model_id: i64,
) -> Result<PictureAddonStatus> {
    let store = state.store()?;
    let row = crate::store::models::get(&store, model_id)?;
    let catalog = crate::catalog::load();
    let projector =
        crate::library::catalog_entry_of(&catalog, &row).and_then(|c| c.projector.as_ref());
    Ok(PictureAddonStatus {
        model_id,
        model_name: crate::library::model_name(&catalog, &row),
        sees_pictures: projector.is_some(),
        ready: crate::library::ready_addon(&catalog, &row).is_some(),
        size_bytes: projector.map(|p| p.size_bytes),
        downloading: downloading(&state),
    })
}

/// Refuses to start when the drive is known to be too full. An unknown figure
/// never blocks: the download's own disk-full error covers it.
fn check_space(path: &Path, size_bytes: u64, free: Option<u64>) -> Result<()> {
    let Some(free) = free else {
        return Ok(());
    };
    let have = std::fs::metadata(path.with_extension("part"))
        .map(|m| m.len())
        .unwrap_or(0);
    let still = size_bytes.saturating_sub(have);
    if free < still + DISK_MARGIN {
        return Err(AppError::DiskFull(format!(
            "The picture add-on needs about {} of free space and this drive has {}. Free up some space, then try again.",
            human_bytes(still + DISK_MARGIN),
            human_bytes(free)
        )));
    }
    Ok(())
}

fn emit(app: &AppHandle, ev: PictureAddonDownload) {
    let _ = app.emit(<PictureAddonDownload as tauri_specta::Event>::NAME, ev);
}

/// Downloads the model's picture add-on beside its model file. Progress and
/// the outcome arrive as `pictures://addon-download` events; listen before
/// calling. Does nothing when the add-on is ready or already downloading.
#[tauri::command]
#[specta::specta]
pub async fn download_picture_addon(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: i64,
) -> Result<()> {
    let store = state.store()?;
    let row = crate::store::models::get(&store, model_id)?;
    let catalog = crate::catalog::load();
    let Some(projector) =
        crate::library::catalog_entry_of(&catalog, &row).and_then(|c| c.projector.clone())
    else {
        return Err(AppError::Invalid("This model can't see pictures.".into()));
    };
    if crate::library::ready_addon(&catalog, &row).is_some() {
        return Ok(());
    }
    let path = crate::library::addon_path(Path::new(&row.path));
    let (cancel, door) = {
        let mut slot = state
            .picture_addon_download
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|t| !t.is_cancelled()) {
            return Ok(());
        }
        let t = CancellationToken::new();
        *slot = Some(t.clone());
        (t, state.door()?)
    };

    let free = crate::hardware::free_disk_bytes(path.parent().unwrap_or(&path));
    let size = projector.size_bytes;
    let result = async {
        check_space(&path, size, free)?;
        let progress_app = app.clone();
        let progress = move |p: DownloadProgress| {
            emit(
                &progress_app,
                PictureAddonDownload {
                    model_id,
                    downloaded: p.downloaded,
                    total: p.total.or(Some(size)),
                    bytes_per_sec: p.bytes_per_sec,
                    state: DownloadState::Running,
                    message: None,
                },
            );
        };
        download_file(
            &door,
            &projector.url,
            Purpose::ModelDownload,
            &path,
            &projector.sha256,
            progress,
            cancel.clone(),
        )
        .await?;
        Ok::<_, AppError>(())
    }
    .await;

    {
        let st = app.state::<AppState>();
        let mut slot = st
            .picture_addon_download
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Leave a newer download (started after this one was paused) alone.
        let newer = cancel.is_cancelled() && slot.as_ref().is_some_and(|t| !t.is_cancelled());
        if !newer {
            *slot = None;
        }
    }

    let partial = || {
        std::fs::metadata(path.with_extension("part"))
            .map(|m| m.len())
            .unwrap_or(0)
    };
    let (state_kind, message, downloaded) = match &result {
        Ok(()) => (DownloadState::Done, None, size),
        Err(AppError::Cancelled) => (DownloadState::Paused, None, partial()),
        Err(e) => (
            DownloadState::Error,
            Some(download_error_text(e)),
            partial(),
        ),
    };
    emit(
        &app,
        PictureAddonDownload {
            model_id,
            downloaded,
            total: Some(size),
            bytes_per_sec: 0.0,
            state: state_kind,
            message,
        },
    );
    result?;
    Ok(())
}

/// Pauses the download. Starting it again resumes from where it stopped.
#[tauri::command]
#[specta::specta]
pub fn cancel_picture_addon_download(state: State<'_, AppState>) {
    if let Some(t) = state
        .picture_addon_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        t.cancel();
    }
}
