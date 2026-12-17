//! Library commands: the catalog with fit badges, installed models, the
//! model folder. The rules live in `library`; these unwrap app state.

use crate::catalog;
use crate::chat::service::ActiveStreams;
use crate::commands::first_run::{EnginePhase, spawn_download, start_engine};
use crate::compare::MSG_COMPARE_RUNNING;
use crate::engine::router::MSG_UNLOAD_BUSY;
use crate::error::{AppError, Result};
use crate::hardware;
use crate::library::hf::{self, HfFiles, HfRepo};
use crate::library::{self, LibraryView, RealFiles};
use crate::{AppState, MSG_LOADING};
use std::path::PathBuf;
use tauri::{AppHandle, State};

pub const MSG_BUSY_STREAMING: &str =
    "A reply is being written. Wait for it to finish, or stop it, then try again.";
pub const MSG_BUSY_DOWNLOADING: &str =
    "A download is running. Wait for it to finish, or pause it, then try again.";

/// Why the model folder cannot be moved now: a reply, or only a
/// comparison, is being written. `None`: nothing is.
pub fn move_refusal(streams: &ActiveStreams) -> Option<&'static str> {
    if streams.is_idle() {
        None
    } else if streams.only_comparison() {
        Some(MSG_COMPARE_RUNNING)
    } else {
        Some(MSG_BUSY_STREAMING)
    }
}

fn join_error(what: &str, e: tauri::Error) -> AppError {
    crate::log_error!("{what} did not finish: {e}");
    AppError::Failed("That did not finish. Try again.".into())
}

/// The catalog with a fit badge for this PC, the installed models and the
/// model folder.
#[tauri::command]
#[specta::specta]
pub async fn library_view(state: State<'_, AppState>) -> Result<LibraryView> {
    let store = state.store()?;
    let dir = state.models_dir()?;
    tauri::async_runtime::spawn_blocking(move || {
        let hw = hardware::detect(&dir);
        library::library_view(&store, &catalog::load(), &hw, &dir)
    })
    .await
    .map_err(|e| join_error("library view", e))?
}

/// Downloads a catalog model with the same downloader and `setup://download`
/// events as first run. It does not become the default. Calling it while a
/// download runs does nothing.
#[tauri::command]
#[specta::specta]
pub fn download_library_model(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<()> {
    let model = catalog::load()
        .get(&model_id)
        .cloned()
        .ok_or_else(|| AppError::Invalid("That model is not in the list.".into()))?;
    spawn_download(app, &state, model, false)
}

/// Searches Hugging Face for GGUF models. The search goes through the
/// network door and shows in the network log.
#[tauri::command]
#[specta::specta]
pub async fn hf_search(state: State<'_, AppState>, query: String) -> Result<Vec<HfRepo>> {
    let door = state.door()?;
    hf::search(&door, &hf::base(), &query).await
}

/// The model files of a Hugging Face repo at its current version, each with
/// a fit badge for this PC, the license and notes about what was left out.
/// Pass the returned `revision` to `hf_download`.
#[tauri::command]
#[specta::specta]
pub async fn hf_files(state: State<'_, AppState>, repo: String) -> Result<HfFiles> {
    let door = state.door()?;
    let store = state.store()?;
    let dir = state.models_dir()?;
    let mut listing = hf::files(&door, &hf::base(), &repo).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let hw = hardware::detect(&dir);
        let calibration = library::calibration_for_estimates(&store, &catalog::load());
        hf::add_fit(&mut listing, &hw, calibration);
        listing
    })
    .await
    .map_err(|e| join_error("Hugging Face file list", e))
}

/// Downloads one file from the version (`revision`, 40 hex characters) that
/// `hf_files` returned, with the checksum Hugging Face lists for it. Same
/// downloader and `setup://download` events as the catalog, with the model id
/// `hf:<repo>/<file>`. It does not become the default. The file name, repo and
/// revision are checked before anything is requested. Calling it while a
/// download runs does nothing.
#[tauri::command]
#[specta::specta]
pub async fn hf_download(
    app: AppHandle,
    state: State<'_, AppState>,
    repo: String,
    file: String,
    revision: String,
) -> Result<()> {
    let store = state.store()?;
    let door = state.door()?;
    let dir = state.models_dir()?;
    let model =
        hf::prepare_download(&store, &door, &hf::base(), &dir, &repo, &file, &revision).await?;
    spawn_download(app, &state, model, false)
}

/// Deletes an installed model's file. Refused while a page is writing a
/// reply with it, while a comparison runs, and for the default model. A loaded model is unloaded
/// first (Windows will not delete a file that is open); the default model
/// is loaded again afterwards.
#[tauri::command]
#[specta::specta]
pub async fn delete_model(app: AppHandle, state: State<'_, AppState>, id: i64) -> Result<()> {
    let store = state.store()?;
    let streams = state.active_streams.clone();
    // The refusals first, so nothing is unloaded for a delete that cannot happen.
    library::check_delete(&store, &streams, &catalog::load(), id)?;
    let ((), unloaded) = state
        .router
        .while_unloaded(Some(id), library::MSG_IN_USE, move || {
            library::delete_model(&store, &streams, &catalog::load(), id)
        })
        .await?;
    if unloaded {
        start_engine(app, None);
    }
    Ok(())
}

/// Chooses the model new pages start with.
#[tauri::command]
#[specta::specta]
pub fn set_default_model(state: State<'_, AppState>, id: i64) -> Result<()> {
    library::set_default_model(&*state.store()?, &catalog::load(), id)
}

/// Moves the model files to `path` and uses that folder from now on.
/// Returns the folder. Everything stays where it was if the move fails.
///
/// The running model is stopped for the move (Windows will not move a file
/// that is open) and started again afterwards.
#[tauri::command]
#[specta::specta]
pub async fn set_model_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<String> {
    if let Some(busy) = move_refusal(&state.active_streams) {
        return Err(AppError::Invalid(busy.into()));
    }
    let running = |slot: &std::sync::Mutex<Option<tokio_util::sync::CancellationToken>>| {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|t| !t.is_cancelled())
    };
    // A picture add-on downloads into the model folder too.
    if running(&state.download) || running(&state.picture_addon_download) {
        return Err(AppError::Invalid(MSG_BUSY_DOWNLOADING.into()));
    }
    if state.engine_slot.get() == EnginePhase::Starting {
        return Err(AppError::EngineUnavailable(MSG_LOADING.into()));
    }
    let store = state.store()?;
    let current = state.models_dir()?;
    let new = PathBuf::from(path);
    // The router stays locked for the whole move, so no page can load a
    // model from the old folder halfway through.
    let (r, was_running) = state
        .router
        .while_unloaded(None, MSG_UNLOAD_BUSY, move || {
            let free = hardware::free_disk_bytes(&new);
            Ok(library::set_model_dir(
                &store, &RealFiles, &current, &new, free,
            ))
        })
        .await?;
    if was_running {
        start_engine(app, None);
    }
    r.map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::service::COMPARE_SLOT;
    use crate::store::conversations::ConversationId;
    use std::sync::Arc;

    #[test]
    fn a_folder_move_names_what_holds_it_up() {
        let streams = Arc::new(ActiveStreams::default());
        assert_eq!(move_refusal(&streams), None);
        let compare = streams.reserve(COMPARE_SLOT).unwrap();
        assert_eq!(move_refusal(&streams), Some(MSG_COMPARE_RUNNING));
        let page = streams.reserve(ConversationId(1)).unwrap();
        assert_eq!(move_refusal(&streams), Some(MSG_BUSY_STREAMING));
        drop(compare);
        assert_eq!(move_refusal(&streams), Some(MSG_BUSY_STREAMING));
        drop(page);
        assert_eq!(move_refusal(&streams), None);
    }
}
