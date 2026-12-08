//! The remote engine: connect with a pasted code, show what is saved,
//! forget it, and move a page back to this computer.
//!
//! The key lives in `remote_engines.secret` (the encrypted database) and in
//! the router's connected engine. Nothing here returns it: `RemoteView` has
//! no field that could hold it, errors are the plain sentences of
//! `engine::remote_code` and `engine::remote`, and the key is never logged.

use crate::AppState;
use crate::catalog;
use crate::chat::service::ActiveStreams;
use crate::engine::remote::RemoteEngine;
use crate::engine::remote_code;
use crate::engine::router::{self, EngineRouter, MSG_REMOTE_BUSY, PageModel};
use crate::error::{AppError, Result};
use crate::net::NetDoor;
use crate::net::remote::check_remote_url;
use crate::store::Store;
use crate::store::conversations::ConversationId;
use crate::store::remote::{self as saved, NewRemote, RemoteRow};
use serde::Serialize;
use std::sync::Arc;
use tauri::State;

/// The saved remote engine as the window sees it. Never holds the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteView {
    pub id: i64,
    /// The engine's host name.
    pub label: String,
    /// The model it serves (as it said the last time it was reached).
    pub model: String,
    /// Its context size in tokens (the server's own).
    pub context: u32,
    /// Plain http on the local network: show the warning.
    pub lan_http_warning: bool,
    /// Whether it answered the last time it was asked (`null`: not asked
    /// since the app opened).
    pub reachable: Option<bool>,
}

/// Refused when a plain-http LAN code was sent without the person's yes.
pub const MSG_LAN_HTTP_UNCONFIRMED: &str = "This engine uses plain http on your local network, so the key would travel unprotected. Confirm that you trust this network, then connect again.";

/// What a pasted code says, found without sending anything anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCodeCheck {
    /// The engine's host name.
    pub label: String,
    /// Plain http on the local network: ask before connecting.
    pub lan_http: bool,
}

/// Checks a code with no network: the window asks about a plain-http LAN
/// engine before the key is sent anywhere.
pub fn check(code: &str) -> Result<RemoteCodeCheck> {
    let code = remote_code::parse(code)?;
    Ok(RemoteCodeCheck {
        label: code.url.host_str().unwrap_or("remote engine").to_string(),
        lan_http: code.lan_http,
    })
}

fn view(row: &RemoteRow, router: &EngineRouter) -> RemoteView {
    let lan_http_warning = url::Url::parse(&row.url)
        .ok()
        .and_then(|u| check_remote_url(&u).ok())
        .is_some_and(|c| c.lan_http);
    RemoteView {
        id: row.id,
        label: row.label.clone(),
        model: row.last_model.clone().unwrap_or_default(),
        context: row.last_context.unwrap_or(0),
        lan_http_warning,
        reachable: router.remote_reachable(row.id),
    }
}

/// Checks the code, connects (through the door) and saves the engine,
/// replacing the saved one (the window asks first). A bad code, an engine
/// that cannot be reached or one that refuses the key saves nothing. A
/// plain-http LAN engine is refused, before anything is sent, unless the
/// person said yes to it (`allow_lan_http`).
pub async fn connect(
    store: &Store,
    router: &EngineRouter,
    door: Arc<NetDoor>,
    streams: &ActiveStreams,
    code: &str,
    allow_lan_http: bool,
) -> Result<RemoteView> {
    // Checked before anything is sent anywhere.
    let code = remote_code::parse(code)?;
    if code.lan_http && !allow_lan_http {
        return Err(AppError::Invalid(MSG_LAN_HTTP_UNCONFIRMED.into()));
    }
    if router::remote_reply_in_flight(store, streams) {
        return Err(AppError::Invalid(MSG_REMOTE_BUSY.into()));
    }
    let label = code.url.host_str().unwrap_or("remote engine").to_string();
    let engine = RemoteEngine::connect(&code.url, code.key.clone(), door).await?;
    let id = saved::save(
        store,
        &NewRemote {
            label: &label,
            url: code.url.as_str(),
            secret: &code.key,
            model: engine.model(),
            context: crate::engine::Engine::context_size(&engine),
        },
    )?;
    router.install_remote(id, engine);
    let row = saved::get(store, id)?.ok_or(AppError::NotFound)?;
    Ok(view(&row, router))
}

/// The saved remote engine, if any. Sends nothing.
pub fn status(store: &Store, router: &EngineRouter) -> Result<Option<RemoteView>> {
    Ok(saved::saved(store)?.map(|r| view(&r, router)))
}

/// Removes the saved engine and its key. Pages that used it keep their
/// history; they say the model isn't available and offer this computer's.
/// Refused while a reply is being written with it.
pub fn forget(store: &Store, router: &EngineRouter, streams: &ActiveStreams) -> Result<bool> {
    if router::remote_reply_in_flight(store, streams) {
        return Err(AppError::Invalid(MSG_REMOTE_BUSY.into()));
    }
    let had = saved::forget(store)?;
    router.drop_remote();
    Ok(had)
}

/// Check a pasted code without sending anything.
#[tauri::command]
#[specta::specta]
pub fn check_remote_code(code: String) -> Result<RemoteCodeCheck> {
    check(&code)
}

/// Connect to a remote engine with the code its notebook printed. Replaces
/// the saved one. `allow_lan_http`: the person said yes to plain http on
/// the local network.
#[tauri::command]
#[specta::specta]
pub async fn connect_remote(
    state: State<'_, AppState>,
    code: String,
    allow_lan_http: bool,
) -> Result<RemoteView> {
    let store = state.store()?;
    let door = state.door()?;
    connect(
        &store,
        &state.router,
        door,
        &state.active_streams,
        &code,
        allow_lan_http,
    )
    .await
}

/// The saved remote engine, or null.
#[tauri::command]
#[specta::specta]
pub fn remote_status(state: State<'_, AppState>) -> Result<Option<RemoteView>> {
    status(&*state.store()?, &state.router)
}

/// Forget the remote engine and its key.
#[tauri::command]
#[specta::specta]
pub fn forget_remote(state: State<'_, AppState>) -> Result<()> {
    let store = state.store()?;
    if forget(&store, &state.router, &state.active_streams)? {
        // Squeeze the freed space out of the file, in the background.
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = store.vacuum() {
                crate::log_error!("vacuum after forgetting the remote engine failed: {e:?}");
            }
        });
    }
    Ok(())
}

/// Switch a page to the default model on this computer, with a note in
/// the page. Only on the person's click.
#[tauri::command]
#[specta::specta]
pub fn use_local_for_page(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
) -> Result<PageModel> {
    router::use_local_for_page(
        &*state.store()?,
        &state.router,
        &catalog::load(),
        conversation_id,
    )
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
