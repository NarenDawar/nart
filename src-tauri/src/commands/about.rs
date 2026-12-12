//! The "About you" page: short facts the person approved, sent with every
//! page's system prompt. Each command returns the whole view after a change.

use crate::AppState;
use crate::error::Result;
use crate::store::about::{self, AboutFact, MAX_FACT_CHARS, MAX_FACTS};
use crate::store::Store;
use serde::Serialize;
use tauri::State;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AboutView {
    pub enabled: bool,
    pub facts: Vec<AboutFact>,
    pub max_facts: u32,
    pub max_chars: u32,
}

fn view(store: &Store) -> Result<AboutView> {
    Ok(AboutView {
        enabled: about::enabled(store),
        facts: about::list(store)?,
        max_facts: MAX_FACTS as u32,
        max_chars: MAX_FACT_CHARS as u32,
    })
}

#[tauri::command]
#[specta::specta]
pub fn about_view(state: State<'_, AppState>) -> Result<AboutView> {
    view(&*state.store()?)
}

#[tauri::command]
#[specta::specta]
pub fn add_about_fact(state: State<'_, AppState>, text: String) -> Result<AboutView> {
    let store = state.store()?;
    about::add(&store, &text)?;
    view(&store)
}

#[tauri::command]
#[specta::specta]
pub fn update_about_fact(state: State<'_, AppState>, id: i64, text: String) -> Result<AboutView> {
    let store = state.store()?;
    about::update(&store, id, &text)?;
    view(&store)
}

#[tauri::command]
#[specta::specta]
pub fn delete_about_fact(state: State<'_, AppState>, id: i64) -> Result<AboutView> {
    let store = state.store()?;
    about::delete(&store, id)?;
    view(&store)
}

#[tauri::command]
#[specta::specta]
pub fn set_about_enabled(state: State<'_, AppState>, on: bool) -> Result<AboutView> {
    let store = state.store()?;
    about::set_enabled(&store, on)?;
    view(&store)
}
