//! The small search model: its Settings row, download and cancel. The model
//! is fetched beside the chat models and is never registered in the models
//! table. When it finishes, every project with a folder gets its missing
//! meaning vectors.

use crate::AppState;
use crate::commands::first_run::{DownloadState, download_error_text};
use crate::error::{AppError, Result};
use crate::net::Purpose;
use crate::net::download::{DownloadProgress, download_file, human_bytes};
use crate::rag::search_model;
use crate::store::projects;
use serde::Serialize;
use std::path::Path;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;
use url::Url;

/// Free space kept on top of the file itself, so the drive is not filled to
/// the last byte.
const DISK_MARGIN: u64 = 64 * 1024 * 1024;

/// What the Settings row shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchModelStatus {
    pub installed: bool,
    pub size_bytes: u64,
    pub downloading: bool,
}

/// The `rag://search-model-download` event, while the search model downloads.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchModelDownload {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    pub state: DownloadState,
    /// For `error`: what happened and what to do, in plain words.
    pub message: Option<String>,
}

impl tauri_specta::Event for SearchModelDownload {
    const NAME: &'static str = "rag://search-model-download";
}

fn downloading(state: &AppState) -> bool {
    state
        .search_model_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| !t.is_cancelled())
}

/// Whether the model is installed and whether it is downloading now.
#[tauri::command]
#[specta::specta]
pub fn search_model_status(state: State<'_, AppState>) -> Result<SearchModelStatus> {
    let models_dir = state.models_dir()?;
    Ok(SearchModelStatus {
        installed: search_model::installed(&models_dir),
        size_bytes: search_model::SIZE_BYTES,
        downloading: downloading(&state),
    })
}

/// Refuses to start when the drive is known to be too full. An unknown figure
/// never blocks: the download's own disk-full error covers it.
fn check_space(path: &Path, free: Option<u64>) -> Result<()> {
    let Some(free) = free else {
        return Ok(());
    };
    let have = std::fs::metadata(path.with_extension("part"))
        .map(|m| m.len())
        .unwrap_or(0);
    let still = search_model::SIZE_BYTES.saturating_sub(have);
    if free < still + DISK_MARGIN {
        return Err(AppError::DiskFull(format!(
            "The search model needs about {} of free space and this drive has {}. Free up some space, then try again.",
            human_bytes(still + DISK_MARGIN),
            human_bytes(free)
        )));
    }
    Ok(())
}

fn emit(app: &AppHandle, ev: SearchModelDownload) {
    let _ = app.emit(<SearchModelDownload as tauri_specta::Event>::NAME, ev);
}

/// Downloads the search model beside the chat models. Progress and the
/// outcome arrive as `rag://search-model-download` events; listen before
/// calling. Does nothing when it is installed or already downloading.
#[tauri::command]
#[specta::specta]
pub async fn download_search_model(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let models_dir = state.models_dir()?;
    if search_model::installed(&models_dir) {
        return Ok(());
    }
    let path = search_model::path(&models_dir);
    let (cancel, door) = {
        let mut slot = state
            .search_model_download
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|t| !t.is_cancelled()) {
            return Ok(());
        }
        let t = CancellationToken::new();
        *slot = Some(t.clone());
        (t, state.door()?)
    };

    let free = crate::hardware::free_disk_bytes(&models_dir);
    let result = async {
        check_space(&path, free)?;
        let url = Url::parse(search_model::URL).map_err(|_| {
            AppError::Failed("The search model address is invalid. Reinstall the app.".into())
        })?;
        let progress_app = app.clone();
        let progress = move |p: DownloadProgress| {
            emit(
                &progress_app,
                SearchModelDownload {
                    downloaded: p.downloaded,
                    total: p.total.or(Some(search_model::SIZE_BYTES)),
                    bytes_per_sec: p.bytes_per_sec,
                    state: DownloadState::Running,
                    message: None,
                },
            );
        };
        download_file(
            &door,
            &url,
            Purpose::SearchModelDownload,
            &path,
            search_model::SHA256,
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
            .search_model_download
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Leave a newer download (started after this one was paused) alone.
        let newer = cancel.is_cancelled() && slot.as_ref().is_some_and(|t| !t.is_cancelled());
        if !newer {
            *slot = None;
        }
    }

    let (state_kind, message, downloaded) = match &result {
        Ok(()) => (DownloadState::Done, None, search_model::SIZE_BYTES),
        Err(AppError::Cancelled) => (
            DownloadState::Paused,
            None,
            std::fs::metadata(path.with_extension("part"))
                .map(|m| m.len())
                .unwrap_or(0),
        ),
        Err(e) => (
            DownloadState::Error,
            Some(download_error_text(e)),
            std::fs::metadata(path.with_extension("part"))
                .map(|m| m.len())
                .unwrap_or(0),
        ),
    };
    emit(
        &app,
        SearchModelDownload {
            downloaded,
            total: Some(search_model::SIZE_BYTES),
            bytes_per_sec: 0.0,
            state: state_kind,
            message,
        },
    );
    result?;

    // Every project with a folder gets its missing vectors now.
    let state = app.state::<AppState>();
    if let Ok(all) = state.store().and_then(|s| projects::list(s.as_ref())) {
        for project in all {
            if project.folder.is_some() {
                crate::rag::start(&app, project.id);
            }
        }
    }
    Ok(())
}

/// Pauses the download. Starting it again resumes from where it stopped.
#[tauri::command]
#[specta::specta]
pub fn cancel_search_model_download(state: State<'_, AppState>) {
    if let Some(t) = state
        .search_model_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        t.cancel();
    }
}
