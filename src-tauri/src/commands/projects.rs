//! Projects: named groups of pages with shared instructions. Each command
//! returns the changed value.

use crate::AppState;
use crate::error::Result;
use crate::store::conversations::{self, ConversationId};
use crate::store::projects::{self, Project, ProjectId};
use tauri::State;

#[tauri::command]
#[specta::specta]
pub fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    projects::list(&*state.store()?)
}

#[tauri::command]
#[specta::specta]
pub fn create_project(state: State<'_, AppState>, name: String) -> Result<Project> {
    projects::create(&*state.store()?, &name)
}

#[tauri::command]
#[specta::specta]
pub fn rename_project(state: State<'_, AppState>, id: ProjectId, name: String) -> Result<Project> {
    projects::rename(&*state.store()?, id, &name)
}

#[tauri::command]
#[specta::specta]
pub fn set_project_instructions(
    state: State<'_, AppState>,
    id: ProjectId,
    instructions: String,
) -> Result<Project> {
    projects::set_instructions(&*state.store()?, id, &instructions)
}

/// Deletes the project; its pages are kept, outside any project.
#[tauri::command]
#[specta::specta]
pub fn delete_project(state: State<'_, AppState>, id: ProjectId) -> Result<()> {
    projects::delete(&*state.store()?, id)
}

/// Put a page in a project, or take it out with `null`.
#[tauri::command]
#[specta::specta]
pub fn set_conversation_project(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    project_id: Option<ProjectId>,
) -> Result<()> {
    let store = state.store()?;
    if let Some(p) = project_id {
        projects::get(&store, p)?;
    }
    conversations::set_project(&store, conversation_id, project_id)
}
