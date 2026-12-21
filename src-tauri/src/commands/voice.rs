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

/// What dictation wrote down, and whether recording stopped at the time cap.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DictationResult {
    pub text: String,
    pub limit_reached: bool,
}

/// The `voice://level` event: microphone loudness, 0..1.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct VoiceLevel {
    pub level: f32,
}

impl tauri_specta::Event for VoiceLevel {
    const NAME: &'static str = "voice://level";
}

/// The `voice://limit` event: recording stopped because it reached the cap.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
pub struct VoiceLimit {}

impl tauri_specta::Event for VoiceLimit {
    const NAME: &'static str = "voice://limit";
}

/// Names of the microphones available for dictation.
#[tauri::command]
#[specta::specta]
pub async fn list_microphones() -> Vec<String> {
    // Off the main thread: device enumeration sets up COM.
    tokio::task::spawn_blocking(voice::record::list_devices)
        .await
        .unwrap_or_default()
}

/// Starts recording for dictation using the saved microphone. The level and
/// limit events arrive as `voice://level` and `voice://limit`.
#[tauri::command]
#[specta::specta]
pub async fn start_dictation(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let models_dir = state.models_dir()?;
    if !voice::model::installed(&models_dir) {
        return Err(AppError::Invalid(
            "The speech model isn't downloaded yet.".into(),
        ));
    }
    let store = state.store()?;
    let device = crate::commands::settings::voice_input_device(&store);
    let level_app = app.clone();
    let limit_app = app;
    // Opening the device can take seconds; keep it off the async workers.
    let recorder_app = level_app.clone();
    tokio::task::spawn_blocking(move || {
        recorder_app.state::<AppState>().recorder.start(
            &device,
            Box::new(move |level| {
                let _ = level_app.emit(
                    <VoiceLevel as tauri_specta::Event>::NAME,
                    VoiceLevel { level },
                );
            }),
            Box::new(move || {
                let _ = limit_app.emit(<VoiceLimit as tauri_specta::Event>::NAME, VoiceLimit {});
            }),
        )
    })
    .await
    .map_err(|e| AppError::Failed(format!("Recording could not start: {e}")))?
    .map_err(AppError::Invalid)
}

/// Stops recording, turns the speech into text, and drops the audio.
#[tauri::command]
#[specta::specta]
pub async fn stop_dictation(app: AppHandle, state: State<'_, AppState>) -> Result<DictationResult> {
    let (samples, limit_reached) = {
        let app = app.clone();
        tokio::task::spawn_blocking(move || app.state::<AppState>().recorder.stop())
            .await
            .map_err(|e| AppError::Failed(format!("Recording could not stop: {e}")))?
            .map_err(AppError::Invalid)?
    };
    let models_dir = state.models_dir()?;
    let model_path = voice::model::path(&models_dir);
    let text = state
        .transcriber
        .clone()
        .transcribe(model_path, samples)
        .await
        .map_err(AppError::Invalid)?;
    Ok(DictationResult {
        text,
        limit_reached,
    })
}

/// Stops recording and drops the audio without turning it into text.
#[tauri::command]
#[specta::specta]
pub fn cancel_dictation(state: State<'_, AppState>) -> Result<()> {
    state.recorder.cancel();
    Ok(())
}
