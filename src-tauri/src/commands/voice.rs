//! The speech model: its Settings row, download and cancel. The model is
//! fetched beside the chat models and is never registered in the models
//! table. Unlike the search model, nothing starts when the download ends.

use crate::AppState;
use crate::commands::first_run::{DownloadState, download_error_text};
use crate::error::{AppError, Result};
use crate::net::Purpose;
use crate::net::download::{DownloadProgress, download_file, human_bytes};
use crate::voice;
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
pub struct SpeechModelStatus {
    pub installed: bool,
    pub size_bytes: u64,
    pub downloading: bool,
}

/// The `voice://model-download` event, while the speech model downloads.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelDownload {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    pub state: DownloadState,
    /// For `error`: what happened and what to do, in plain words.
    pub message: Option<String>,
}

impl tauri_specta::Event for SpeechModelDownload {
    const NAME: &'static str = "voice://model-download";
}

fn downloading(state: &AppState) -> bool {
    state
        .speech_model_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| !t.is_cancelled())
}

/// Whether the model is installed and whether it is downloading now.
#[tauri::command]
#[specta::specta]
pub fn speech_model_status(state: State<'_, AppState>) -> Result<SpeechModelStatus> {
    let models_dir = state.models_dir()?;
    Ok(SpeechModelStatus {
        installed: voice::model::installed(&models_dir),
        size_bytes: voice::model::SIZE_BYTES,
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
    let still = voice::model::SIZE_BYTES.saturating_sub(have);
    if free < still + DISK_MARGIN {
        return Err(AppError::DiskFull(format!(
            "The speech model needs about {} of free space and this drive has {}. Free up some space, then try again.",
            human_bytes(still + DISK_MARGIN),
            human_bytes(free)
        )));
    }
    Ok(())
}

fn emit(app: &AppHandle, ev: SpeechModelDownload) {
    let _ = app.emit(<SpeechModelDownload as tauri_specta::Event>::NAME, ev);
}

/// Downloads the speech model beside the chat models. Progress and the
/// outcome arrive as `voice://model-download` events; listen before calling.
/// Does nothing when it is installed or already downloading.
#[tauri::command]
#[specta::specta]
pub async fn download_speech_model(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let models_dir = state.models_dir()?;
    if voice::model::installed(&models_dir) {
        return Ok(());
    }
    let path = voice::model::path(&models_dir);
    let (cancel, door) = {
        let mut slot = state
            .speech_model_download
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
        let url = Url::parse(voice::model::URL).map_err(|_| {
            AppError::Failed("The speech model address is invalid. Reinstall the app.".into())
        })?;
        let progress_app = app.clone();
        let progress = move |p: DownloadProgress| {
            emit(
                &progress_app,
                SpeechModelDownload {
                    downloaded: p.downloaded,
                    total: p.total.or(Some(voice::model::SIZE_BYTES)),
                    bytes_per_sec: p.bytes_per_sec,
                    state: DownloadState::Running,
                    message: None,
                },
            );
        };
        download_file(
            &door,
            &url,
            Purpose::SpeechModelDownload,
            &path,
            voice::model::SHA256,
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
            .speech_model_download
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Leave a newer download (started after this one was paused) alone.
        let newer = cancel.is_cancelled() && slot.as_ref().is_some_and(|t| !t.is_cancelled());
        if !newer {
            *slot = None;
        }
    }

    let (state_kind, message, downloaded) = match &result {
        Ok(()) => (DownloadState::Done, None, voice::model::SIZE_BYTES),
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
        SpeechModelDownload {
            downloaded,
            total: Some(voice::model::SIZE_BYTES),
            bytes_per_sec: 0.0,
            state: state_kind,
            message,
        },
    );
    result
}

/// Pauses the download. Starting it again resumes from where it stopped.
#[tauri::command]
#[specta::specta]
pub fn cancel_speech_model_download(state: State<'_, AppState>) -> Result<()> {
    if let Some(t) = state
        .speech_model_download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        t.cancel();
    }
    Ok(())
}
