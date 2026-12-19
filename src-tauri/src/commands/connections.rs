//! Connections (MCP): the Settings page's commands and the status event.
use crate::AppState;
use crate::error::AppError;
use crate::mcp::asks::Decision;
use crate::mcp::config::{self, ServerSpec};
use crate::mcp::store::{self, ServerRow};
use crate::mcp::{self, Manager, Status};
use crate::store::conversations::MessageId;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use tauri::State;

/// One tool of a connection, for its row in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTool {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub always_allowed: bool,
}

/// One connection as Settings shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub id: i64,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_keys: Vec<String>,
    pub command_line: String,
    pub enabled: bool,
    pub confirmed: bool,
    pub status: Status,
    pub tools: Vec<ConnectionTool>,
    pub token_estimate: u32,
}

/// The `connections://status` event, on every status change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    pub id: i64,
    pub status: Status,
}

impl tauri_specta::Event for ConnectionStatus {
    const NAME: &'static str = "connections://status";
}

fn token_estimate(row: &ServerRow) -> u32 {
    let mut taken = HashSet::new();
    let definitions: Vec<Value> = mcp::tools::row_definitions(row, &mut taken)
        .into_iter()
        .map(|(_, _, def)| def)
        .collect();
    mcp::tools::tokens_estimate(mcp::tools::definitions_chars(&definitions))
}

fn view(manager: &Manager, row: ServerRow) -> ConnectionView {
    let status = manager.status(row.id);
    let command_line = config::command_line(&row.spec);
    let env_keys = row.spec.env.keys().cloned().collect();
    let token_estimate = token_estimate(&row);
    let disabled: HashSet<&str> = row.disabled_tools.iter().map(String::as_str).collect();
    let tools = row
        .tools
        .iter()
        .map(|t| ConnectionTool {
            name: t.name.clone(),
            description: t.description.clone(),
            enabled: !disabled.contains(t.name.as_str()),
            always_allowed: row.always_allow.iter().any(|a| a == &t.name),
        })
        .collect();
    ConnectionView {
        id: row.id,
        name: row.spec.name,
        command: row.spec.command,
        args: row.spec.args,
        env_keys,
        command_line,
        enabled: row.enabled,
        confirmed: row.confirmed,
        status,
        tools,
        token_estimate,
    }
}

/// Every connection, with its status, tools and token estimate.
#[tauri::command]
#[specta::specta]
pub fn list_connections(state: State<'_, AppState>) -> Result<Vec<ConnectionView>, AppError> {
    let store = state.store()?;
    let rows = store::list(&store)?;
    Ok(rows
        .into_iter()
        .map(|row| view(&state.connections, row))
        .collect())
}

/// Reads pasted config text without saving anything.
#[tauri::command]
#[specta::specta]
pub fn parse_connections(text: String) -> Result<Vec<ServerSpec>, AppError> {
    config::parse_pasted(&text).map_err(AppError::Invalid)
}

/// Saves every spec or none. They are unconfirmed and not started.
#[tauri::command]
#[specta::specta]
pub fn add_connections(
    state: State<'_, AppState>,
    specs: Vec<ServerSpec>,
) -> Result<Vec<ConnectionView>, AppError> {
    let store = state.store()?;
    let rows = store::add_many(&store, &specs)?;
    Ok(rows
        .into_iter()
        .map(|row| view(&state.connections, row))
        .collect())
}

/// Marks the command line as accepted and starts the connection.
#[tauri::command]
#[specta::specta]
pub fn confirm_connection(state: State<'_, AppState>, id: i64) -> Result<ConnectionView, AppError> {
    let store = state.store()?;
    let row = store::set_confirmed(&store, id, true)?;
    state.connections.start(store.clone(), id);
    Ok(view(&state.connections, row))
}

/// Stops the connection, saves the new spec, and starts it again if the
/// command line is still confirmed.
#[tauri::command]
#[specta::specta]
pub async fn update_connection(
    state: State<'_, AppState>,
    id: i64,
    spec: ServerSpec,
) -> Result<ConnectionView, AppError> {
    let store = state.store()?;
    state.connections.stop(id).await;
    let row = store::update_spec(&store, id, &spec)?;
    if row.confirmed {
        state.connections.start(store.clone(), id);
    }
    Ok(view(&state.connections, row))
}

/// Turns the connection on (starts it) or off (stops it).
#[tauri::command]
#[specta::specta]
pub async fn set_connection_enabled(
    state: State<'_, AppState>,
    id: i64,
    on: bool,
) -> Result<ConnectionView, AppError> {
    let store = state.store()?;
    let row = store::set_enabled(&store, id, on)?;
    if on {
        state.connections.start(store.clone(), id);
    } else {
        state.connections.stop(id).await;
    }
    Ok(view(&state.connections, row))
}

/// Shows or hides one tool of the connection.
#[tauri::command]
#[specta::specta]
pub fn set_connection_tool(
    state: State<'_, AppState>,
    id: i64,
    tool: String,
    enabled: bool,
) -> Result<ConnectionView, AppError> {
    let store = state.store()?;
    let row = store::set_tool_disabled(&store, id, &tool, !enabled)?;
    Ok(view(&state.connections, row))
}

/// Remembers (or forgets) that one tool may run without asking.
#[tauri::command]
#[specta::specta]
pub fn set_tool_always_allow(
    state: State<'_, AppState>,
    id: i64,
    tool: String,
    on: bool,
) -> Result<ConnectionView, AppError> {
    let store = state.store()?;
    let row = store::set_always_allow(&store, id, &tool, on)?;
    Ok(view(&state.connections, row))
}

/// Stops the connection and starts it again.
#[tauri::command]
#[specta::specta]
pub async fn restart_connection(
    state: State<'_, AppState>,
    id: i64,
) -> Result<ConnectionView, AppError> {
    let store = state.store()?;
    let row = store::get(&store, id)?;
    state.connections.stop(id).await;
    state.connections.start(store.clone(), id);
    Ok(view(&state.connections, row))
}

/// Stops the connection and deletes it.
#[tauri::command]
#[specta::specta]
pub async fn remove_connection(state: State<'_, AppState>, id: i64) -> Result<(), AppError> {
    let store = state.store()?;
    state.connections.stop(id).await;
    store::remove(&store, id)?;
    Ok(())
}

/// Answers a pending approval card for a connection tool call.
#[tauri::command]
#[specta::specta]
pub fn answer_tool_ask(
    state: State<'_, AppState>,
    reply_id: MessageId,
    call_id: String,
    decision: Decision,
) -> bool {
    state.connections.answer(reply_id.0, &call_id, decision)
}
