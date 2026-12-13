//! A project's folder index: choosing the folder, starting a run, and
//! reporting progress. The work itself lives in `crate::rag`.

use crate::AppState;
use crate::chat::attachments::is_remote_or_device_path;
use crate::error::{AppError, Result};
use crate::rag;
use crate::rag::index::{self, IndexStatus};
use crate::store::projects::{self, Project, ProjectId};
use std::path::{Path, PathBuf};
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

/// The file at `rel` inside `folder`, canonicalized, refusing anything that
/// escapes it. A `../` path that leaves the folder is refused.
fn resolve_inside(folder: &Path, rel: &str) -> Result<PathBuf> {
    let folder = folder
        .canonicalize()
        .map_err(|_| AppError::Invalid("That file is not in this project's folder.".into()))?;
    let file = folder
        .join(rel)
        .canonicalize()
        .map_err(|_| AppError::Invalid("That file is no longer in the folder.".into()))?;
    if !file.starts_with(&folder) {
        return Err(AppError::Invalid(
            "That file is not in this project's folder.".into(),
        ));
    }
    Ok(file)
}

/// Shows a file of the project's folder, selected in File Explorer. It is
/// never opened or run from here: a folder can hold scripts, and a click on a
/// source must not start one. `rel_path` must stay inside the folder: both
/// paths are canonicalized and the file's path must start with the folder's.
#[tauri::command]
#[specta::specta]
pub fn open_project_file(
    state: State<'_, AppState>,
    project_id: ProjectId,
    rel_path: String,
) -> Result<()> {
    let store = state.store()?;
    let folder = projects::get(&store, project_id)?
        .folder
        .ok_or_else(|| AppError::Invalid("That project has no folder.".into()))?;
    let file = resolve_inside(Path::new(&folder), &rel_path)?;
    #[cfg(target_os = "windows")]
    {
        // `canonicalize` gives a `\\?\` path, which Explorer does not take.
        let shown = file.to_string_lossy();
        let shown = shown.strip_prefix(r"\\?\").unwrap_or(&shown);
        std::process::Command::new("explorer")
            .arg(format!("/select,{shown}"))
            .spawn()
            .map_err(|e| AppError::Io(e.to_string()))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = file;
        Err(AppError::Invalid(
            "Showing files is only available on Windows for now.".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_file_resolves_and_an_escape_is_refused() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("folder");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("notes.md"), "hello").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("inner.txt"), "x").unwrap();
        // A file that exists outside the folder, reachable with `../`.
        std::fs::write(outer.path().join("outside.txt"), "secret").unwrap();

        let resolved = resolve_inside(&root, "notes.md").unwrap();
        assert!(resolved.starts_with(root.canonicalize().unwrap()));
        assert!(resolved.ends_with("notes.md"));
        assert!(resolve_inside(&root, "sub/inner.txt").is_ok());

        // A `../` escape is refused.
        let err = resolve_inside(&root, "../outside.txt").unwrap_err();
        assert!(
            matches!(err, AppError::Invalid(m) if m == "That file is not in this project's folder.")
        );
        // A missing file is reported as gone.
        let err = resolve_inside(&root, "missing.txt").unwrap_err();
        assert!(
            matches!(err, AppError::Invalid(m) if m == "That file is no longer in the folder.")
        );
    }
}
