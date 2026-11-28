pub mod brand;
pub mod catalog;
pub mod chat;
pub mod commands;
#[cfg(debug_assertions)]
mod dev;
pub mod engine;
pub mod error;
pub mod hardware;
pub mod net;
pub mod store;

use chat::attachments::PendingAttachments;
use chat::service::{ActiveStreams, ChatStream};
use engine::Engine;
use engine::sidecar::Supervisor;
use error::{AppError, Result};
use net::NetDoor;
use std::sync::{Arc, OnceLock, RwLock};
use store::Store;

/// Shown when a chat command runs before a model has been started.
pub const MSG_NO_MODEL: &str = "No model is running yet. Choose a model, then try again.";

/// Everything the commands share.
///
/// The store and the network door are set once, when the database opens
/// (it may stay closed, for example when its key is missing; Task 12 routes
/// that to the recovery screen). The supervisor is set once a model is chosen
/// and started (first run, Task 12); nothing starts a model at launch here.
#[derive(Default)]
pub struct AppState {
    store: OnceLock<Arc<Store>>,
    door: OnceLock<Arc<NetDoor>>,
    supervisor: RwLock<Option<Arc<Supervisor>>>,
    pub active_streams: Arc<ActiveStreams>,
    /// Files picked for a message that has not been sent yet (memory only).
    pub pending: PendingAttachments,
}

impl AppState {
    /// Installs the opened database and the network door built on it.
    /// Only the first call has an effect.
    pub fn set_store(&self, store: Arc<Store>) -> Result<()> {
        if self.store.get().is_some() {
            return Ok(());
        }
        let door = Arc::new(NetDoor::new(store.clone())?);
        let _ = self.door.set(door);
        let _ = self.store.set(store);
        Ok(())
    }

    pub fn store(&self) -> Result<Arc<Store>> {
        self.store.get().cloned().ok_or_else(|| {
            AppError::Database("it is locked until its key is found. Restart the app.".into())
        })
    }

    pub fn door(&self) -> Result<Arc<NetDoor>> {
        self.door.get().cloned().ok_or_else(|| {
            AppError::Database("it is locked until its key is found. Restart the app.".into())
        })
    }

    /// Installs (or replaces) the running engine's supervisor.
    pub fn set_supervisor(&self, sup: Option<Arc<Supervisor>>) {
        *self.supervisor.write().unwrap_or_else(|e| e.into_inner()) = sup;
    }

    /// The running engine, or `EngineUnavailable` when no model is started.
    pub fn engine(&self) -> Result<Arc<dyn Engine>> {
        let guard = self.supervisor.read().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(sup) => Ok(sup.engine() as Arc<dyn Engine>),
            None => Err(AppError::EngineUnavailable(MSG_NO_MODEL.into())),
        }
    }
}

/// Commands and events exposed to the webview, with their TypeScript types.
///
/// Integer ids are exported as `number`: they are SQLite row ids, far below
/// 2^53, so the cast is exact.
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    use commands::{chat, conversations};
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            chat::send_message,
            chat::regenerate,
            chat::edit_message,
            chat::stop_generation,
            chat::get_thread,
            chat::switch_branch,
            chat::attach_file,
            chat::drop_attachment,
            chat::page_room,
            conversations::list_conversations,
            conversations::rename_conversation,
            conversations::delete_conversation,
        ])
        .events(tauri_specta::collect_events![ChatStream])
        .dangerously_cast_bigints_to_number()
        // Every exported type is only ever sent from Rust, so one shape each.
        .disable_serde_phases()
}

/// Opens the database in the per-user data folder. Leaves the store unset when
/// the key is missing or opening fails; Task 12 shows the recovery screen.
fn open_store(app: &tauri::App, state: &AppState) {
    use tauri::Manager;
    let Ok(base) = app.path().local_data_dir() else {
        return;
    };
    let dir = base.join("localchat");
    match Store::open_or_create(&dir, &store::key::KeyringSource) {
        Ok(store::OpenOutcome::Opened(s)) => {
            if let Err(e) = state.set_store(Arc::new(s)) {
                eprintln!("network setup failed: {e}");
            }
        }
        Ok(store::OpenOutcome::KeyMissing) => eprintln!("database key is missing"),
        Err(e) => eprintln!("database could not be opened: {e}"),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = specta_builder();
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            use tauri::Manager;
            builder.mount_events(app);
            open_store(app, &app.state::<AppState>());
            #[cfg(debug_assertions)]
            dev::start_dev_model(app.handle());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `src/ipc/bindings.ts` must match the Rust commands. To regenerate it:
    /// `UPDATE_BINDINGS=1 cargo test bindings_are_current` in `src-tauri`.
    #[test]
    fn bindings_are_current() {
        let committed =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/ipc/bindings.ts");
        let tmp = tempfile::tempdir().unwrap();
        let fresh = tmp.path().join("bindings.ts");
        specta_builder()
            .export(
                specta_typescript::Typescript::default().header(
                    "// Generated from the Rust commands by tauri-specta. Do not edit.\n// Regenerate: UPDATE_BINDINGS=1 cargo test bindings_are_current (in src-tauri).",
                ),
                &fresh,
            )
            .unwrap();
        let fresh = std::fs::read_to_string(&fresh)
            .unwrap()
            .replace("\r\n", "\n");
        if std::env::var_os("UPDATE_BINDINGS").is_some() {
            std::fs::create_dir_all(committed.parent().unwrap()).unwrap();
            std::fs::write(&committed, &fresh).unwrap();
            return;
        }
        let current = std::fs::read_to_string(&committed)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            current == fresh,
            "src/ipc/bindings.ts is out of date; run UPDATE_BINDINGS=1 cargo test bindings_are_current"
        );
    }

    #[test]
    fn engine_is_unavailable_until_a_model_starts() {
        let s = AppState::default();
        assert!(matches!(s.engine(), Err(AppError::EngineUnavailable(m)) if m == MSG_NO_MODEL));
        assert!(matches!(s.store(), Err(AppError::Database(_))));
    }
}
