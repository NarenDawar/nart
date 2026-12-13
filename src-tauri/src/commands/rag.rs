//! A project's folder index: choosing the folder, starting a run, and
//! reporting progress. The work itself lives in `crate::rag`.

use crate::AppState;
use crate::chat::attachments::is_remote_or_device_path;
use crate::error::{AppError, Result};
use crate::rag;
use crate::rag::index::{self, IndexStatus};
use crate::store::projects::{self, Project, ProjectId};
use std::path::Path;
use tauri::{AppHandle, State};

pub const MSG_REMOTE_FOLDER: &str = "Choose a folder on this computer.";
pub const MSG_UNREADABLE_FOLDER: &str = "That folder can't be opened. Choose another one.";

/// Chooses (or clears, with `None`) the folder whose files the project
/// indexes. A new folder starts indexing at once; the same folder only
/// refreshes.
#[tauri::command]
#[specta::specta]
pub fn set_project_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    id: ProjectId,
    folder: Option<String>,
) -> Result<Project> {
    let store = state.store()?;
    let Some(path) = folder else {
        state.indexing.cancel(id);
        index::clear(&store, id)?;
        return projects::set_folder(&store, id, None);
    };

    let path = Path::new(&path);
    if is_remote_or_device_path(path) {
        return Err(AppError::Invalid(MSG_REMOTE_FOLDER.into()));
    }
    if !path.is_dir() {
        return Err(AppError::Invalid(MSG_UNREADABLE_FOLDER.into()));
    }
    let folder = path.to_string_lossy().into_owned();
    let current = projects::get(&store, id)?;
    if current.folder.as_deref() != Some(folder.as_str()) {
        state.indexing.cancel(id);
        index::clear(&store, id)?;
        projects::set_folder(&store, id, Some(&folder))?;
    }
    rag::start(&app, id);
    projects::get(&store, id)
}

/// Indexes the project's folder again. Does nothing when it has no folder.
#[tauri::command]
#[specta::specta]
pub fn index_project(app: AppHandle, state: State<'_, AppState>, id: ProjectId) -> Result<()> {
    let store = state.store()?;
    if projects::get(&store, id)?.folder.is_some() {
        rag::start(&app, id);
    }
    Ok(())
}

/// The project's index counts, and whether a run is going on now.
#[tauri::command]
#[specta::specta]
pub fn project_index_status(state: State<'_, AppState>, id: ProjectId) -> Result<IndexStatus> {
    let mut status = index::status(&*state.store()?, id)?;
    status.running = state.indexing.is_running(id);
    Ok(status)
}
