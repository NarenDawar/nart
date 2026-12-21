pub mod brand;
pub mod catalog;
pub mod chat;
pub mod commands;
pub mod compare;
#[cfg(debug_assertions)]
mod dev;
pub mod engine;
pub mod error;
pub mod hardware;
pub mod library;
pub mod logging;
pub mod mcp;
pub mod net;
pub mod rag;
pub mod store;
pub mod summon;
pub mod tools;
pub mod updater;
pub mod voice;

use chat::attachments::PendingAttachments;
use chat::service::{ActiveStreams, ChatStream};
use commands::first_run::{EnginePhase, EngineSlot, SetupDownload};
use engine::Engine;
use engine::router::{EngineRouter, PageEngines};
use error::{AppError, Result};
use net::NetDoor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use store::Store;
use store::key::KeySource;
use tokio_util::sync::CancellationToken;

/// Shown when a chat command runs before a model has been started.
pub const MSG_NO_MODEL: &str = "No model is running yet. Choose a model, then try again.";
/// Shown when a chat command runs while the model is still loading.
pub const MSG_LOADING: &str = "The model is still loading. Try again in a moment.";

/// Shown when a command needs the notebook while it is still locked.
pub const MSG_LOCKED: &str = "Your notebook is still locked. Close the app and open it again.";

/// How opening the database at launch went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OpenState {
    /// Not tried yet (only before launch finishes, and in tests).
    #[default]
    NotOpened,
    Opened,
    /// The database exists but its key is gone. Nothing was touched.
    KeyMissing,
    /// The database exists but the stored key does not unlock it (a data
    /// folder copied from another PC, or a damaged file). Nothing was touched.
    WrongKey,
    /// The notebook is locked with a passphrase and nothing has been opened.
    Locked,
    /// Opening failed for another reason. The message is for people.
    Failed(String),
}

/// A key source the commands can share across threads.
pub type SharedKeys = Arc<dyn KeySource + Send + Sync>;

/// Everything the commands share.
///
/// The store and the network door are set once, when the database opens. It
/// may stay closed at launch (its key is missing); `reset_after_key_loss`
/// then opens a fresh one. The router loads a page's model when the page
/// needs it (and the default model at launch, or at the end of first run).
pub struct AppState {
    store: OnceLock<Arc<Store>>,
    door: OnceLock<Arc<NetDoor>>,
    open_state: RwLock<OpenState>,
    /// The folder holding the database (and `models/`).
    data_dir: OnceLock<PathBuf>,
    keys: OnceLock<SharedKeys>,
    /// Which engine answers a page; holds the one loaded model.
    pub router: EngineRouter,
    /// Starting / ready / failed, for the status line and first run.
    pub engine_slot: Arc<EngineSlot>,
    /// Set by the debug-only dev hook (`MOSS_DEV_MODEL`).
    pub dev_model: std::sync::atomic::AtomicBool,
    pub active_streams: Arc<ActiveStreams>,
    /// Set once the network door's activity is being sent to the webview.
    pub net_forwarder: std::sync::atomic::AtomicBool,
    /// Files picked for a message that has not been sent yet (memory only).
    pub pending: PendingAttachments,
    /// The model download in progress, if any (cancel = pause).
    pub download: Mutex<Option<CancellationToken>>,
    /// The speed check in progress, if any (cancel = skip).
    pub calibration: commands::first_run::TokenSlot,
    /// Wrong passphrases since launch; each one lengthens the wait.
    pub unlock_failures: std::sync::atomic::AtomicU32,
    /// The newest update found by a check, until it is installed.
    pub update: Mutex<Option<updater::Manifest>>,
    /// Set while an update downloads and its installer starts.
    pub update_installing: std::sync::atomic::AtomicBool,
    /// The loaded local engine is the optional CUDA build.
    pub engine_on_cuda: std::sync::atomic::AtomicBool,
    /// The faster engine download in progress, if any (cancel = pause).
    pub engine_download: Mutex<Option<CancellationToken>>,
    /// The search model download in progress, if any (cancel = pause).
    pub search_model_download: Mutex<Option<CancellationToken>>,
    /// The speech model download in progress, if any (cancel = pause).
    pub speech_model_download: Mutex<Option<CancellationToken>>,
    /// The picture add-on download in progress, if any (cancel = pause).
    pub picture_addon_download: Mutex<Option<CancellationToken>>,
    /// The folder index jobs running now, with their cancel flags.
    pub indexing: rag::Indexing,
    /// The search engine (search model in embedding mode), started on demand.
    pub embedder: rag::embedder::Embedder,
    /// The in-process speech transcriber, loaded on demand.
    pub transcriber: Arc<voice::transcribe::Transcriber>,
    /// Microphone recording for dictation, one at a time.
    pub recorder: voice::record::Recorder,
    /// Local MCP connection processes and their status.
    pub connections: Arc<mcp::Manager>,
}

impl Default for AppState {
    fn default() -> Self {
        let active_streams = Arc::new(ActiveStreams::default());
        let engine_slot = Arc::new(EngineSlot::default());
        AppState {
            store: OnceLock::new(),
            door: OnceLock::new(),
            open_state: RwLock::default(),
            data_dir: OnceLock::new(),
            keys: OnceLock::new(),
            router: EngineRouter::new(active_streams.clone(), engine_slot.clone()),
            engine_slot,
            dev_model: Default::default(),
            active_streams,
            net_forwarder: Default::default(),
            pending: PendingAttachments::default(),
            download: Mutex::default(),
            calibration: Default::default(),
            unlock_failures: Default::default(),
            update: Mutex::default(),
            update_installing: Default::default(),
            engine_on_cuda: Default::default(),
            engine_download: Mutex::default(),
            search_model_download: Mutex::default(),
            speech_model_download: Mutex::default(),
            picture_addon_download: Mutex::default(),
            indexing: rag::Indexing::default(),
            embedder: rag::embedder::Embedder::default(),
            transcriber: Arc::new(voice::transcribe::Transcriber::default()),
            recorder: voice::record::Recorder::default(),
            connections: Arc::default(),
        }
    }
}

impl AppState {
    /// Installs the opened database and the network door built on it.
    /// Only the first call has an effect.
    pub fn set_store(&self, store: Arc<Store>) -> Result<()> {
        if self.store.get().is_some() {
            return Ok(());
        }
        let door = Arc::new(NetDoor::new(store.clone())?);
        self.router.set_door(door.clone());
        let _ = self.door.set(door);
        let _ = self.store.set(store.clone());
        self.set_open_state(OpenState::Opened);
        match mcp::store::list(&store) {
            Ok(rows) => {
                for row in rows {
                    if row.enabled && row.confirmed {
                        self.connections.start(store.clone(), row.id);
                    }
                }
            }
            Err(e) => crate::log_error!("connections could not be loaded: {e:?}"),
        }
        Ok(())
    }

    pub fn store(&self) -> Result<Arc<Store>> {
        self.store
            .get()
            .cloned()
            .ok_or_else(|| AppError::Failed(MSG_LOCKED.into()))
    }

    pub fn door(&self) -> Result<Arc<NetDoor>> {
        self.door
            .get()
            .cloned()
            .ok_or_else(|| AppError::Failed(MSG_LOCKED.into()))
    }

    pub fn open_state(&self) -> OpenState {
        self.open_state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_open_state(&self, s: OpenState) {
        *self.open_state.write().unwrap_or_else(|e| e.into_inner()) = s;
    }

    /// Where the database lives. Set once at launch.
    pub fn set_location(&self, dir: PathBuf, keys: SharedKeys) {
        let _ = self.data_dir.set(dir);
        let _ = self.keys.set(keys);
    }

    pub fn data_dir(&self) -> Result<&Path> {
        self.data_dir.get().map(PathBuf::as_path).ok_or_else(|| {
            AppError::Failed(
                "The app's data folder could not be found. Close the app and open it again.".into(),
            )
        })
    }

    pub fn keys(&self) -> Result<SharedKeys> {
        self.keys
            .get()
            .cloned()
            .ok_or_else(|| AppError::KeyStore("not set up yet".into()))
    }

    /// Opens the database at the recorded location, or tries again after a
    /// failure. A missing key leads to `KeyMissing` and touches nothing. The
    /// raw reason for a failure goes to the log; the screen gets plain words.
    pub fn try_open(&self) {
        let (Ok(dir), Ok(keys)) = (self.data_dir().map(Path::to_path_buf), self.keys()) else {
            crate::log_error!("database could not be opened: the data folder is unknown");
            self.set_open_state(OpenState::Failed("the data folder is unknown".into()));
            return;
        };
        match store::passphrase::open_at_launch(&dir, &*keys) {
            Ok(store::passphrase::Launch::Locked) => self.set_open_state(OpenState::Locked),
            Ok(store::passphrase::Launch::Open(outcome)) => self.open_outcome(outcome),
            Err(e) => {
                crate::log_error!("database could not be opened: {e:?}");
                self.set_open_state(OpenState::Failed(e.to_string()));
            }
        }
    }

    fn open_outcome(&self, outcome: store::OpenOutcome) {
        match outcome {
            store::OpenOutcome::Opened(s) => {
                if let Err(e) = self.set_store(Arc::new(s)) {
                    crate::log_error!("network setup failed: {e:?}");
                    self.set_open_state(OpenState::Failed(e.to_string()));
                }
            }
            store::OpenOutcome::KeyMissing => self.set_open_state(OpenState::KeyMissing),
            store::OpenOutcome::WrongKey => {
                crate::log_error!(
                    "database could not be opened: the stored key does not unlock it"
                );
                self.set_open_state(OpenState::WrongKey);
            }
        }
    }

    /// Downloaded model files live here: the folder chosen in the library,
    /// else `models` next to the database.
    pub fn models_dir(&self) -> Result<PathBuf> {
        let chosen = self
            .store()
            .ok()
            .and_then(|s| library::configured_model_dir(&s));
        Ok(chosen.unwrap_or(self.data_dir()?.join("models")))
    }

    /// The chat service's engine source: the router over `store`.
    pub fn page_engines(&self, store: Arc<Store>) -> PageEngines {
        PageEngines {
            router: self.router.clone(),
            store,
        }
    }

    /// The running engine, or `EngineUnavailable` saying why there is none.
    pub fn engine(&self) -> Result<Arc<dyn Engine>> {
        match self.router.current() {
            Some(engine) => Ok(engine),
            None => Err(match self.engine_slot.get() {
                EnginePhase::Starting => AppError::EngineUnavailable(MSG_LOADING.into()),
                EnginePhase::Failed { message, .. } => AppError::EngineUnavailable(message),
                _ => AppError::EngineUnavailable(MSG_NO_MODEL.into()),
            }),
        }
    }
}

/// Commands and events exposed to the webview, with their TypeScript types.
///
/// Integer ids are exported as `number`: they are SQLite row ids, far below
/// 2^53, so the cast is exact. Byte counts are below 2^53 too (8 PiB).
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    use commands::{
        about, canvas, chat, compare, connections, conversations, faster_engine, first_run,
        library, passphrase, picture_addon, presets, privacy, projects, rag, remote, search_model,
        settings, updates, voice,
    };
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            chat::send_message,
            chat::web_available,
            chat::regenerate,
            chat::edit_message,
            chat::stop_generation,
            chat::get_thread,
            chat::switch_branch,
            chat::attach_file,
            chat::picture_status,
            chat::attach_picture,
            chat::attachment_picture,
            chat::drop_attachment,
            chat::page_room,
            canvas::get_canvas,
            canvas::open_canvas,
            canvas::save_canvas,
            canvas::set_canvas_open,
            canvas::undo_canvas,
            canvas::attach_canvas,
            canvas::save_canvas_file,
            connections::list_connections,
            connections::parse_connections,
            connections::add_connections,
            connections::confirm_connection,
            connections::update_connection,
            connections::set_connection_enabled,
            connections::set_connection_tool,
            connections::set_tool_always_allow,
            connections::restart_connection,
            connections::remove_connection,
            connections::answer_tool_ask,
            compare::start_compare,
            compare::stop_compare,
            compare::retry_compare,
            compare::get_compare,
            compare::list_compares,
            compare::vote_compare,
            compare::delete_compare,
            compare::keep_chatting,
            conversations::list_conversations,
            conversations::get_page_model,
            conversations::set_page_model,
            conversations::rename_conversation,
            conversations::delete_conversation,
            first_run::app_status,
            first_run::hardware_report,
            first_run::start_model_download,
            first_run::cancel_model_download,
            first_run::get_update_checks,
            first_run::set_update_checks,
            first_run::run_calibration,
            first_run::cancel_calibration,
            first_run::engine_status,
            first_run::retry_engine,
            first_run::reset_after_key_loss,
            passphrase::key_mode,
            passphrase::unlock,
            passphrase::set_passphrase,
            passphrase::remove_passphrase,
            first_run::discard_partial_download,
            library::library_view,
            library::download_library_model,
            library::hf_search,
            library::hf_files,
            library::hf_download,
            library::delete_model,
            library::set_default_model,
            library::set_model_dir,
            presets::list_presets,
            presets::save_preset,
            presets::duplicate_preset,
            presets::delete_preset,
            presets::export_preset,
            presets::import_preset,
            presets::get_page_preset,
            presets::set_page_preset,
            settings::get_settings,
            settings::update_settings,
            settings::summon_status,
            settings::set_summon_shortcut,
            settings::beta_hardware_report,
            about::about_view,
            about::add_about_fact,
            about::update_about_fact,
            about::delete_about_fact,
            about::set_about_enabled,
            projects::list_projects,
            projects::create_project,
            projects::rename_project,
            projects::set_project_instructions,
            projects::delete_project,
            projects::set_conversation_project,
            rag::set_project_folder,
            rag::index_project,
            rag::project_index_status,
            rag::open_project_file,
            search_model::search_model_status,
            search_model::download_search_model,
            search_model::cancel_search_model_download,
            voice::speech_model_status,
            voice::download_speech_model,
            voice::cancel_speech_model_download,
            voice::list_microphones,
            voice::start_dictation,
            voice::stop_dictation,
            voice::cancel_dictation,
            picture_addon::picture_addon_status,
            picture_addon::download_picture_addon,
            picture_addon::cancel_picture_addon_download,
            faster_engine::faster_engine_status,
            faster_engine::download_faster_engine,
            faster_engine::cancel_faster_engine_download,
            faster_engine::remove_faster_engine,
            faster_engine::retry_faster_engine,
            updates::check_for_update,
            updates::available_update,
            updates::install_update,
            privacy::network_log,
            privacy::net_activity_now,
            privacy::export_conversation,
            privacy::export_all,
            privacy::delete_all_data,
            remote::check_remote_code,
            remote::connect_remote,
            remote::remote_status,
            remote::forget_remote,
            remote::use_local_for_page,
        ])
        .events(tauri_specta::collect_events![
            ChatStream,
            crate::compare::run::CompareStream,
            SetupDownload,
            privacy::NetActivityEvent,
            updates::UpdateProgress,
            faster_engine::FasterEngineProgress,
            crate::summon::SummonShown,
            crate::rag::index::IndexStatus,
            search_model::SearchModelDownload,
            voice::SpeechModelDownload,
            voice::VoiceLevel,
            voice::VoiceLimit,
            picture_addon::PictureAddonDownload,
            connections::ConnectionStatus
        ])
        .dangerously_cast_bigints_to_number()
        // Every exported type is only ever sent from Rust, so one shape each.
        .disable_serde_phases()
}

/// The per-user data folder and key source. Debug builds can point both
/// elsewhere for testing: `MOSS_DEV_DATA_DIR` (a folder) and
/// `MOSS_DEV_KEY=memory` (a key kept in memory only, so the Windows
/// Credential Manager is never touched and the key is gone after exit).
fn location(app: &tauri::App) -> Option<(PathBuf, SharedKeys)> {
    use tauri::Manager;
    #[cfg(debug_assertions)]
    {
        if let Some(found) = dev::location() {
            return Some(found);
        }
    }
    let base = app.path().local_data_dir().ok()?;
    Some((base.join("localchat"), Arc::new(store::key::KeyringSource)))
}

/// Opens the database in the data folder and records how it went:
/// `KeyMissing` leads to the recovery screen and touches nothing.
fn open_store(app: &tauri::App, state: &AppState) {
    let Some((dir, keys)) = location(app) else {
        log_error!("the app's data folder could not be found; no log file");
        state.set_open_state(OpenState::Failed(
            "The app's data folder could not be found.".into(),
        ));
        return;
    };
    // First thing: from here on, raw causes have somewhere to go.
    logging::init(&dir);
    log_info!("{} {} starting", brand::APP_NAME, env!("CARGO_PKG_VERSION"));
    state.set_location(dir, keys);
    state.try_open();
}

/// Stops the model engine and waits briefly for it to exit. Runs when the
/// app closes: `tauri::App::run` ends the process without dropping the app
/// state, so nothing else would stop it. Returns whether there was one.
pub fn shutdown_engine(state: &AppState) -> bool {
    state.recorder.cancel();
    state.indexing.cancel_all();
    state.embedder.stop_now_blocking();
    state.transcriber.unload_now();
    state.router.shutdown(engine::router::ENGINE_EXIT_WAIT)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = specta_builder();
    #[allow(unused_mut)]
    let mut context = tauri::generate_context!();
    #[cfg(debug_assertions)]
    dev::pass_driver_browser_args(context.config_mut());
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        summon::on_pressed(app);
                    }
                })
                .build(),
        )
        .manage(AppState::default())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            use tauri::Manager;
            #[cfg(debug_assertions)]
            if let Ok(base) = app.path().local_data_dir()
                && let Err(msg) = dev::guard(&base.join("localchat"))
            {
                crate::log_error!("{msg}");
                std::process::exit(2);
            }
            builder.mount_events(app);
            let state = app.state::<AppState>();
            let handle = app.handle().clone();
            state.connections.on_change(Box::new(move |id, status| {
                use tauri::Emitter as _;
                let _ = handle.emit(
                    <commands::connections::ConnectionStatus as tauri_specta::Event>::NAME,
                    commands::connections::ConnectionStatus { id, status },
                );
            }));
            state
                .router
                .set_launcher(Arc::new(commands::first_run::SidecarLauncher::new(
                    app.handle().clone(),
                )));
            open_store(app, &state);
            summon::apply_saved(app.handle());
            commands::privacy::ensure_net_forwarder(app.handle(), &state);
            #[cfg(debug_assertions)]
            dev::start_dev_model(app.handle());
            commands::updates::start_launch_check(app.handle().clone());
            // A model is already installed: load it now, in the background.
            if !state.dev_model.load(std::sync::atomic::Ordering::SeqCst)
                && commands::first_run::status(&state).kind
                    == commands::first_run::AppStatusKind::Ready
            {
                commands::first_run::start_engine(app.handle().clone(), None);
            }
            Ok(())
        })
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| {
            use tauri::Manager;
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                let state = app.state::<AppState>();
                shutdown_engine(&state);
                tauri::async_runtime::block_on(async {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        state.connections.stop_all(),
                    )
                    .await;
                });
            }
        });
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

    #[tokio::test]
    async fn closing_the_app_stops_the_engine() {
        let s = AppState::default();
        assert!(!shutdown_engine(&s));
        let (sup, proc_killed) = engine::sidecar::tests::running_supervisor().await;
        let sup = Arc::new(sup);
        s.router.install_pinned(sup.clone(), false);
        assert!(shutdown_engine(&s));
        assert!(proc_killed());
        assert_eq!(
            sup.engine().state(),
            engine::llama::EngineState::Unavailable
        );
        assert!(s.engine().is_err());
        // A second exit event finds nothing left to stop.
        assert!(!shutdown_engine(&s));
    }

    #[test]
    fn engine_is_unavailable_until_a_model_starts() {
        let s = AppState::default();
        assert!(matches!(s.engine(), Err(AppError::EngineUnavailable(m)) if m == MSG_NO_MODEL));
        assert!(matches!(s.store(), Err(AppError::Failed(m)) if m == MSG_LOCKED));
    }
}
