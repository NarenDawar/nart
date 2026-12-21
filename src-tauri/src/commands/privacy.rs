//! What the privacy promise rests on, shown to the user: the network log,
//! the live "using the internet" feed, exports, and delete all data.
//!
//! The logic is in plain functions over `Store` / `ActiveStreams` so it can be
//! tested without Tauri; the commands only unwrap app state.

use crate::catalog::{self, Catalog};
use crate::chat::attachments::PendingAttachments;
use crate::chat::export::{self, ExportAllResult, ExportFormat};
use crate::chat::service::{ActiveStreams, DeleteGuard};
use crate::commands::first_run::{self, AppStatusKind, EnginePhase};
use crate::error::{AppError, Result};
use crate::net::NetActivity;
use crate::store::Store;
use crate::store::conversations::ConversationId;
use crate::store::key::KeySource;
use crate::store::network_log::{self, NetLogEntry};
use crate::{AppState, OpenState};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::broadcast;

// ----------------------------------------------------------- network log

/// Most entries the page asks for.
pub const MAX_LOG_ROWS: u32 = 500;

/// The reason for a request, in plain words. The log stores a short label
/// (`Purpose::label`); an unknown one is shown capitalized.
pub fn describe_purpose(label: &str) -> String {
    match label {
        "model download" => "Downloading a model".to_string(),
        "Hugging Face search" => "Searching Hugging Face for models".to_string(),
        "update check" => "Checking for an update".to_string(),
        "Remote engine" => "Talking to your remote engine".to_string(),
        other => {
            let mut c = other.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Only a host name is ever shown: nothing after the first slash, question
/// mark or hash, and no sign-in part or port. The log stores bare hosts, so
/// this guards against a future change putting an address there.
pub fn clean_host(stored: &str) -> String {
    let no_scheme = stored.split_once("://").map_or(stored, |(_, rest)| rest);
    let end = no_scheme.find(['/', '?', '#']).unwrap_or(no_scheme.len());
    let authority = &no_scheme[..end];
    let host = authority.rsplit('@').next().unwrap_or(authority);
    match host.rsplit_once(':') {
        Some((h, port)) if !h.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
            h.to_string()
        }
        _ => host.to_string(),
    }
}

/// The newest requests, for the Settings page: host, purpose in plain words,
/// and when. Never an address.
pub fn log_view(store: &Store, limit: u32) -> Result<Vec<NetLogEntry>> {
    let limit = limit.clamp(1, MAX_LOG_ROWS);
    Ok(network_log::list(store, limit)?
        .into_iter()
        .map(|mut e| {
            e.host = clean_host(&e.host);
            e.purpose = describe_purpose(&e.purpose);
            e
        })
        .collect())
}

/// Requests the app has made, newest first.
#[tauri::command]
#[specta::specta]
pub fn network_log(state: State<'_, AppState>, limit: u32) -> Result<Vec<NetLogEntry>> {
    log_view(&*state.store()?, limit)
}

// ------------------------------------------------------- live activity

/// Requests in flight right now. The status bar asks once when it opens, so
/// it does not claim "on this computer only" while something is already
/// running. Zero while the notebook is still locked: nothing can be sent then.
#[tauri::command]
#[specta::specta]
pub fn net_activity_now(state: State<'_, AppState>) -> u32 {
    state.door().map(|d| d.active()).unwrap_or(0)
}

/// The `net://activity` event: how many requests are in flight right now, and
/// which one just started or finished. `active` 0 means nothing is leaving
/// this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NetActivityEvent {
    pub active: u32,
    pub host: Option<String>,
    /// For a request that started: why, in plain words.
    pub purpose: Option<String>,
}

impl tauri_specta::Event for NetActivityEvent {
    const NAME: &'static str = "net://activity";
}

/// Turns the door's activity into events for the webview. The count is read
/// from the door when each event arrives, so it is right even if the
/// channel dropped some events.
pub fn forward_activity(
    mut rx: broadcast::Receiver<NetActivity>,
    active: impl Fn() -> u32 + Send + 'static,
    emit: impl Fn(NetActivityEvent) + Send + 'static,
) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        loop {
            let event = match rx.recv().await {
                Ok(NetActivity::Started { host, purpose }) => NetActivityEvent {
                    active: active(),
                    host: Some(host),
                    purpose: Some(describe_purpose(purpose.label())),
                },
                Ok(NetActivity::Finished { host }) => NetActivityEvent {
                    active: active(),
                    host: Some(host),
                    purpose: None,
                },
                Err(broadcast::error::RecvError::Lagged(_)) => NetActivityEvent {
                    active: active(),
                    host: None,
                    purpose: None,
                },
                Err(broadcast::error::RecvError::Closed) => break,
            };
            emit(event);
        }
    })
}

/// Starts forwarding once the network door exists. Safe to call again: it
/// does nothing if it already started or the door is not there yet.
pub fn ensure_net_forwarder(app: &AppHandle, state: &AppState) {
    let Ok(door) = state.door() else {
        return;
    };
    if state
        .net_forwarder
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let counter = door.clone();
    let app = app.clone();
    forward_activity(
        door.activity(),
        move || counter.active(),
        move |ev| {
            let _ = app.emit(<NetActivityEvent as tauri_specta::Event>::NAME, ev);
        },
    );
}

// --------------------------------------------------------------- export

fn blocking_error(e: impl std::fmt::Display) -> AppError {
    crate::log_error!("export did not finish: {e}");
    AppError::Failed("The export did not finish. Try again.".into())
}

/// Saves one page to the file picked in the save dialog.
#[tauri::command]
#[specta::specta]
pub async fn export_conversation(
    state: State<'_, AppState>,
    id: ConversationId,
    format: ExportFormat,
    dest: String,
) -> Result<()> {
    let store = state.store()?;
    tauri::async_runtime::spawn_blocking(move || {
        export::write_one(&store, id, format, &PathBuf::from(dest))
    })
    .await
    .map_err(blocking_error)?
}

/// Saves every page, one file each, in a new folder inside the folder picked.
#[tauri::command]
#[specta::specta]
pub async fn export_all(
    state: State<'_, AppState>,
    format: ExportFormat,
    dest_dir: String,
) -> Result<ExportAllResult> {
    let store = state.store()?;
    tauri::async_runtime::spawn_blocking(move || {
        export::write_all(&store, format, &PathBuf::from(dest_dir))
    })
    .await
    .map_err(blocking_error)?
}

// ----------------------------------------------------------- delete all

/// How long to wait for replies being written to stop and save.
pub const DRAIN_LIMIT: Duration = Duration::from_secs(10);

pub const MSG_DELETE_BUSY: &str = "A reply could not be stopped just yet. Wait a moment, then try again. Nothing has been deleted.";
pub const MSG_DELETE_LOADING: &str = "The model is still loading. Wait until it has finished, then try again. Nothing has been deleted.";
pub const MSG_DELETE_DOWNLOAD: &str =
    "A download is still stopping. Try again in a moment. Nothing has been deleted.";
pub const MSG_DELETE_RUNNING: &str = "Deleting is already under way. Wait for it to finish.";
pub const MSG_DELETE_KEPT: &str = "Nothing was deleted. Another program, such as antivirus or a file indexer, is using the notebook file. Close it or wait a moment, then try again.";
pub const MSG_DELETE_BROKEN: &str = "Deleting stopped part way, and Nart could not start a new, empty notebook. Some of your pages may already be gone. Close every window of Nart, then open it again.";
pub const MSG_MODELS_STUCK: &str = "Your pages and the key are deleted. The downloaded models could not be removed because another program is using them. Close it, then delete the models folder inside your localchat data folder (in your user AppData\\Local) yourself.";
pub const MSG_MODELS_NOT_LISTED: &str = "Your pages and the key are deleted. The downloaded models are still on this computer, but Nart could not list them again. Setup may ask you to choose a model.";

/// How a delete that went through ended. `notice` is set when the pages and
/// key are gone but something smaller could not be finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeleteOutcome {
    pub notice: Option<String>,
}

/// The steps that touch the disk, so tests can make each one fail.
#[derive(Clone, Copy)]
pub struct Steps {
    pub wipe: fn(&Path, &dyn KeySource) -> Result<()>,
    pub remove_models: fn(&Path) -> std::io::Result<()>,
    pub reregister: fn(&Store, &Path, &Catalog) -> Result<usize>,
}

impl Steps {
    pub const REAL: Steps = Steps {
        wipe: Store::wipe,
        remove_models: remove_dir_with_retry,
        reregister: first_run::reregister_models,
    };
}

/// What `delete_all` works on. The key source and folder are the real ones in
/// the app and temporary ones in tests.
pub struct EraseTarget<'a> {
    pub store: &'a Store,
    /// The folder holding the database and `models/`.
    pub dir: &'a Path,
    pub keys: &'a (dyn KeySource + Send + Sync),
    pub streams: &'a Arc<ActiveStreams>,
    pub pending: &'a PendingAttachments,
    pub catalog: &'a Catalog,
}

/// Removes a folder, trying again for a moment: a model file stays locked
/// until the engine process that had it open has exited.
fn remove_dir_with_retry(dir: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..30 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("could not remove")))
}

/// Deletes all pages and the key, and the downloaded models too when
/// `also_models`. `deleting` proves the delete flag is held, so nothing new
/// starts meanwhile.
///
/// 1. Replies being written are stopped and saved (so nothing writes to the
///    database mid-delete), then `stop_engine` stops the engine (so it lets
///    go of the model files).
/// 2. The database and key are replaced by an empty database and a new key.
/// 3. With `also_models` the models folder is removed. Otherwise the model
///    files are registered again, as after a lost key, so they are not
///    orphaned and need no new download.
///
/// Failures say what was and was not deleted: before step 2, or when step 2
/// fails with the old database intact, nothing is deleted (`Invalid`); when
/// step 2 fails for good the error is `Wiped`; a problem in step 3 is a
/// `notice` on a delete that otherwise went through. The raw reason is logged.
pub async fn delete_all(
    t: EraseTarget<'_>,
    also_models: bool,
    deleting: &DeleteGuard,
    stop_engine: impl FnOnce() + Send,
) -> Result<DeleteOutcome> {
    delete_all_within(
        t,
        also_models,
        deleting,
        stop_engine,
        DRAIN_LIMIT,
        Steps::REAL,
    )
    .await
}

async fn delete_all_within(
    t: EraseTarget<'_>,
    also_models: bool,
    _deleting: &DeleteGuard,
    stop_engine: impl FnOnce() + Send,
    drain_limit: Duration,
    steps: Steps,
) -> Result<DeleteOutcome> {
    t.streams.stop_all();
    if !t.streams.wait_idle(drain_limit).await {
        return Err(AppError::Invalid(MSG_DELETE_BUSY.into()));
    }
    stop_engine();
    t.pending.clear();
    if let Err(e) = t.store.reset_using(t.dir, t.keys, steps.wipe) {
        crate::log_error!("delete all data failed (kept: {}): {:?}", e.kept, e.cause);
        return Err(if e.kept {
            AppError::Invalid(MSG_DELETE_KEPT.into())
        } else {
            AppError::Wiped(MSG_DELETE_BROKEN.into())
        });
    }
    let models = t.dir.join("models");
    let notice = if also_models {
        let removed = tauri::async_runtime::spawn_blocking(move || (steps.remove_models)(&models))
            .await
            .map_err(blocking_error)?;
        removed.err().map(|e| {
            crate::log_error!("could not remove the models folder: {e:?}");
            MSG_MODELS_STUCK.to_string()
        })
    } else {
        (steps.reregister)(t.store, &models, t.catalog)
            .err()
            .map(|e| {
                crate::log_error!("could not register the kept models again: {e:?}");
                MSG_MODELS_NOT_LISTED.to_string()
            })
    };
    // The new file is small; this only makes sure no free pages or old log
    // remain in it.
    if let Err(e) = t.store.vacuum() {
        crate::log_error!("vacuum after delete all failed: {e:?}");
    }
    Ok(DeleteOutcome { notice })
}

/// Waits for a model download to stop. Returns whether it did, within a few
/// seconds.
async fn wait_download_stopped(state: &AppState) -> bool {
    for _ in 0..200 {
        let running = state
            .download
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        if !running {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// Deletes every page and the encryption key, and the downloaded models too
/// when `also_models`. This cannot be undone. Afterwards the app shows what
/// it shows at launch: first run when no model is installed, or the empty
/// notebook when the kept models were registered again. A `notice` in the
/// result says what could not be finished (the models).
#[tauri::command]
#[specta::specta]
pub async fn delete_all_data(
    app: AppHandle,
    state: State<'_, AppState>,
    also_models: bool,
) -> Result<DeleteOutcome> {
    // One delete at a time; no reply can start from here until it ends.
    let Some(deleting) = state.active_streams.begin_delete() else {
        return Err(AppError::Invalid(MSG_DELETE_RUNNING.into()));
    };
    if matches!(state.engine_slot.get(), EnginePhase::Starting) {
        return Err(AppError::Invalid(MSG_DELETE_LOADING.into()));
    }
    let store = state.store()?;
    let dir = state.data_dir()?.to_path_buf();
    let keys = state.keys()?;
    // Anything else touching the folder stops first.
    if let Some(t) = state
        .download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        t.cancel();
    }
    state.calibration.cancel();
    if !wait_download_stopped(&state).await {
        return Err(AppError::Invalid(MSG_DELETE_DOWNLOAD.into()));
    }

    // The search engine holds the search model open, and indexing writes to
    // the notebook: both stop before anything is removed.
    state.indexing.cancel_all();
    state.embedder.stop_now().await;
    state.recorder.cancel();
    state.transcriber.unload_now();
    let catalog = catalog::load();
    let result = delete_all(
        EraseTarget {
            store: &store,
            dir: &dir,
            keys: &*keys,
            streams: &state.active_streams,
            pending: &state.pending,
            catalog: &catalog,
        },
        also_models,
        &deleting,
        || {
            state.router.unload_now();
            state.engine_slot.set(EnginePhase::None);
        },
    )
    .await;
    if matches!(result, Err(AppError::Wiped(_))) {
        // The store cannot be used: the launch screen says to restart.
        state.set_open_state(OpenState::Failed("delete stopped part way".into()));
    }
    if first_run::status(&state).kind == AppStatusKind::Ready {
        first_run::start_engine(app, None);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::service;
    use crate::engine::{FakeEngine, StreamEvent};
    use crate::net::Purpose;
    use crate::net::tests::door;
    use crate::store::conversations::*;
    use crate::store::key::MemoryKeySource;
    use crate::store::testutil::open;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    // ------------------------------------------------------- network log

    #[test]
    fn purposes_are_in_plain_words() {
        assert_eq!(describe_purpose("model download"), "Downloading a model");
        assert_eq!(
            describe_purpose("Hugging Face search"),
            "Searching Hugging Face for models"
        );
        assert_eq!(describe_purpose("update check"), "Checking for an update");
        assert_eq!(describe_purpose("something new"), "Something new");
        assert_eq!(describe_purpose(""), "");
        // Every reason the door can log has a plain description of its own.
        for p in [
            Purpose::ModelDownload,
            Purpose::HuggingFaceSearch,
            Purpose::UpdateCheck,
            Purpose::RemoteEngine,
        ] {
            assert_ne!(describe_purpose(p.label()), p.label());
        }
    }

    #[test]
    fn only_a_host_is_ever_shown() {
        assert_eq!(clean_host("huggingface.co"), "huggingface.co");
        assert_eq!(
            clean_host("https://cdn.example.com/models/a.gguf?token=secret#x"),
            "cdn.example.com"
        );
        assert_eq!(clean_host("cdn.example.com/a?b=c"), "cdn.example.com");
        assert_eq!(clean_host("user:pw@host.test:8443/x"), "host.test");
        assert_eq!(clean_host("127.0.0.1:4000"), "127.0.0.1");
        assert_eq!(clean_host("localhost?q=1"), "localhost");
    }

    #[test]
    fn the_log_view_is_newest_first_plain_and_limited() {
        let (_d, store, _door) = door();
        for n in 1..=4 {
            network_log::append(
                &store,
                NetLogEntry {
                    at: n,
                    host: format!("host{n}.test/path?secret=1"),
                    purpose: "model download".into(),
                    method: "GET".into(),
                    bytes_in: 10,
                    bytes_out: 0,
                    status: 200,
                },
            )
            .unwrap();
        }
        let v = log_view(&store, 3).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].host, "host4.test");
        assert_eq!(v[0].purpose, "Downloading a model");
        assert_eq!(v[0].at, 4);
        assert!(v.iter().all(|e| !e.host.contains('?')));
        // A limit of zero still returns something sensible rather than nothing.
        assert_eq!(log_view(&store, 0).unwrap().len(), 1);
        assert!(log_view(&open_empty(), 10).unwrap().is_empty());
    }

    fn open_empty() -> Store {
        let (d, _k, s) = crate::store::testutil::fresh();
        std::mem::forget(d);
        s
    }

    // ----------------------------------------------------- live activity

    #[tokio::test]
    async fn the_door_activity_is_forwarded_with_the_live_count() {
        let (_d, _s, door) = door();
        let door = Arc::new(door);
        let seen = Arc::new(Mutex::new(Vec::<NetActivityEvent>::new()));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let counter = door.clone();
        let sink = seen.clone();
        let _task = forward_activity(
            door.activity(),
            move || counter.active(),
            move |ev| {
                sink.lock().unwrap().push(ev.clone());
                let _ = tx.send(ev);
            },
        );

        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(httpmock::Method::GET).path("/m");
                then.status(200).body("ok");
            })
            .await;
        let url = url::Url::parse(&server.url("/m")).unwrap();
        let (_resp, guard) = door
            .get_ranged(&url, Purpose::ModelDownload, None)
            .await
            .unwrap();
        let started = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            started,
            NetActivityEvent {
                active: 1,
                host: Some("127.0.0.1".into()),
                purpose: Some("Downloading a model".into()),
            }
        );
        drop(guard);
        let finished = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(finished.active, 0);
        assert_eq!(finished.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(finished.purpose, None);
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn the_event_is_sent_in_camel_case() {
        let v = serde_json::to_value(NetActivityEvent {
            active: 2,
            host: None,
            purpose: None,
        })
        .unwrap();
        assert_eq!(v["active"], 2);
        assert!(v["host"].is_null());
        assert_eq!(
            <NetActivityEvent as tauri_specta::Event>::NAME,
            "net://activity"
        );
    }

    // -------------------------------------------------------- delete all

    /// A catalog whose models are 4 bytes long, so a tiny file counts as an
    /// installed model (the check compares the file size with the catalog).
    fn tiny_catalog() -> Catalog {
        let mut c = catalog::load();
        for m in &mut c.models {
            m.size_bytes = 4;
        }
        c
    }

    struct Rig {
        dir: tempfile::TempDir,
        keys: MemoryKeySource,
        store: Store,
        streams: Arc<ActiveStreams>,
        pending: PendingAttachments,
        catalog: Catalog,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let keys = MemoryKeySource::default();
        let store = open(dir.path(), &keys);
        Rig {
            dir,
            keys,
            store,
            streams: Arc::new(ActiveStreams::default()),
            pending: PendingAttachments::default(),
            catalog: tiny_catalog(),
        }
    }

    impl Rig {
        fn target(&self) -> EraseTarget<'_> {
            EraseTarget {
                store: &self.store,
                dir: self.dir.path(),
                keys: &self.keys,
                streams: &self.streams,
                pending: &self.pending,
                catalog: &self.catalog,
            }
        }

        fn model_file(&self) -> String {
            let name = self.catalog.default_model().file.clone();
            let models = self.dir.path().join("models");
            std::fs::create_dir_all(&models).unwrap();
            std::fs::write(models.join(&name), b"data").unwrap();
            std::fs::write(models.join("big.gguf.part"), b"partial").unwrap();
            name
        }
    }

    #[tokio::test]
    async fn delete_all_removes_db_key_and_optionally_models() {
        // Keeping the models: the pages and the key go, the model files stay
        // and are registered again.
        let r = rig();
        let c = create_conversation(&r.store, "secret title", None, None).unwrap();
        insert_message(&r.store, NewMessage::user(c, None, "secret text")).unwrap();
        let old_key = r.keys.load().unwrap().unwrap();
        let file = r.model_file();

        delete_all(r.target(), false, &r.streams.begin_delete().unwrap(), || {})
            .await
            .unwrap();
        assert!(list_conversations(&r.store, None).unwrap().is_empty());
        assert_ne!(r.keys.load().unwrap().unwrap(), old_key);
        let bytes = std::fs::read(r.dir.path().join(crate::store::DB_FILE)).unwrap();
        assert!(!bytes.windows(11).any(|w| w == b"secret text"));
        assert!(r.dir.path().join("models").join(&file).is_file());
        let installed = crate::store::models::list_installed(&r.store).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].file, file);

        // Deleting the models too: nothing is left of them.
        let r = rig();
        create_conversation(&r.store, "x", None, None).unwrap();
        r.model_file();
        delete_all(r.target(), true, &r.streams.begin_delete().unwrap(), || {})
            .await
            .unwrap();
        assert!(list_conversations(&r.store, None).unwrap().is_empty());
        assert!(!r.dir.path().join("models").exists());
        assert!(
            crate::store::models::list_installed(&r.store)
                .unwrap()
                .is_empty()
        );
        // The store still works afterwards: a new page can be made.
        create_conversation(&r.store, "fresh", None, None).unwrap();
    }

    #[tokio::test]
    async fn delete_all_leaves_other_folders_alone() {
        let r = rig();
        let sibling = tempfile::tempdir().unwrap();
        std::fs::write(sibling.path().join("keep.txt"), "mine").unwrap();
        r.model_file();
        delete_all(r.target(), true, &r.streams.begin_delete().unwrap(), || {})
            .await
            .unwrap();
        assert!(sibling.path().join("keep.txt").is_file());
    }

    #[tokio::test]
    async fn delete_all_stops_streams_then_the_engine_before_wiping() {
        let r = rig();
        let engine = FakeEngine::new(4096);
        engine.set_delay(Some(Duration::from_millis(30)));
        engine.push_script(
            (0..200)
                .map(|i| StreamEvent::Token(format!("w{i} ")))
                .chain([StreamEvent::Done {
                    completion_tokens: 200,
                    length_limited: false,
                }])
                .collect(),
        );
        let prepared = service::send_message(
            &r.store,
            &engine,
            &r.streams,
            None,
            None,
            "tell me",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let reply_id = prepared.result.assistant_message_id;
        let page = prepared.result.conversation_id;
        let sent = Arc::new(Mutex::new(Vec::new()));
        let sink = sent.clone();
        let streams = r.streams.clone();
        let engine_stopped_with_streams_idle = Arc::new(AtomicBool::new(false));
        let flag = engine_stopped_with_streams_idle.clone();

        let writer = async {
            service::run_reply(&r.store, prepared, &move |ev| {
                sink.lock().unwrap().push(ev);
            })
            .await
        };
        let eraser = async {
            // Let some of the reply arrive first.
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert!(r.streams.is_active(page));
            let saved_before = get_message(&r.store, reply_id).unwrap();
            assert_eq!(saved_before.status, MessageStatus::Streaming);
            delete_all(
                r.target(),
                false,
                &r.streams.begin_delete().unwrap(),
                move || {
                    flag.store(streams.is_idle(), Ordering::SeqCst);
                },
            )
            .await
        };
        let (_outcome, erased) = tokio::join!(writer, eraser);
        erased.unwrap();

        // The reply was told to stop and had finished before the engine was
        // stopped; the stream's last event says so.
        assert!(engine_stopped_with_streams_idle.load(Ordering::SeqCst));
        let events = sent.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.kind == service::StreamKind::Stopped)
        );
        assert!(!events.iter().any(|e| e.kind == service::StreamKind::Done));
        // Then everything was wiped, so the page is gone.
        assert!(list_conversations(&r.store, None).unwrap().is_empty());
        assert!(r.streams.is_idle());
    }

    #[tokio::test]
    async fn delete_all_stops_the_engine_once_and_forgets_waiting_files() {
        let r = rig();
        r.pending.add(crate::chat::attachments::Pending {
            filename: "a.txt".into(),
            text: "secret".into(),
            byte_size: 6,
            tokens: 1,
            picture: None,
        });
        assert_eq!(r.pending.len(), 1);
        let stops = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let s = stops.clone();
        delete_all(
            r.target(),
            false,
            &r.streams.begin_delete().unwrap(),
            move || {
                s.fetch_add(1, Ordering::SeqCst);
            },
        )
        .await
        .unwrap();
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(r.pending.is_empty());
    }

    #[tokio::test]
    async fn delete_all_stops_a_running_comparison_before_wiping() {
        let r = rig();
        create_conversation(&r.store, "x", None, None).unwrap();
        // A comparison is writing: it ends (and frees its slot) a moment
        // after it is told to stop, as a reply does.
        let guard = r.streams.reserve(service::COMPARE_SLOT).unwrap();
        let told = guard.cancel.clone();
        let comparison = tokio::spawn(async move {
            told.cancelled().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(guard);
        });
        let streams = r.streams.clone();
        let idle_at_stop = Arc::new(AtomicBool::new(false));
        let flag = idle_at_stop.clone();
        delete_all(
            r.target(),
            false,
            &r.streams.begin_delete().unwrap(),
            move || flag.store(streams.is_idle(), Ordering::SeqCst),
        )
        .await
        .unwrap();
        comparison.await.unwrap();
        // The engine was stopped only after the comparison let go.
        assert!(idle_at_stop.load(Ordering::SeqCst));
        assert!(list_conversations(&r.store, None).unwrap().is_empty());
        assert!(r.streams.is_idle());
    }

    #[tokio::test]
    async fn delete_all_deletes_nothing_when_a_comparison_will_not_stop() {
        let r = rig();
        create_conversation(&r.store, "keep me", None, None).unwrap();
        let _hold = r.streams.reserve(service::COMPARE_SLOT).unwrap();
        let err = delete_all_within(
            r.target(),
            true,
            &r.streams.begin_delete().unwrap(),
            || {},
            Duration::from_millis(100),
            Steps::REAL,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_DELETE_BUSY));
        assert_eq!(list_conversations(&r.store, None).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn delete_all_deletes_nothing_when_a_reply_will_not_stop() {
        let r = rig();
        let c = create_conversation(&r.store, "keep me", None, None).unwrap();
        let old_key = r.keys.load().unwrap().unwrap();
        // A reply that never lets go of its slot.
        let _hold = r.streams.reserve(c).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let err = delete_all_within(
            r.target(),
            true,
            &r.streams.begin_delete().unwrap(),
            move || flag.store(true, Ordering::SeqCst),
            Duration::from_millis(100),
            Steps::REAL,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_DELETE_BUSY));
        assert!(!stopped.load(Ordering::SeqCst));
        assert_eq!(list_conversations(&r.store, None).unwrap().len(), 1);
        assert_eq!(r.keys.load().unwrap().unwrap(), old_key);
    }

    // ------------------------------------------------ failures and guards

    fn failing_steps() -> Steps {
        Steps {
            wipe: |_, _| Err(AppError::Io("Access is denied. (os error 5)".into())),
            ..Steps::REAL
        }
    }

    async fn run_with(r: &Rig, also_models: bool, steps: Steps) -> Result<DeleteOutcome> {
        let guard = r.streams.begin_delete().unwrap();
        delete_all_within(
            r.target(),
            also_models,
            &guard,
            || {},
            Duration::from_millis(200),
            steps,
        )
        .await
    }

    #[tokio::test]
    async fn a_locked_database_file_deletes_nothing_and_says_so() {
        let r = rig();
        let c = create_conversation(&r.store, "keep me", None, None).unwrap();
        insert_message(&r.store, NewMessage::user(c, None, "still here")).unwrap();
        let key = r.keys.load().unwrap().unwrap();

        let err = run_with(&r, false, failing_steps()).await.unwrap_err();
        // Plain words, never the operating system text.
        assert!(matches!(&err, AppError::Invalid(m) if m == MSG_DELETE_KEPT));
        assert!(!err.to_string().contains("os error"));
        // The old notebook is open again: same data, same key, still writable.
        assert_eq!(list_conversations(&r.store, None).unwrap().len(), 1);
        assert_eq!(r.keys.load().unwrap().unwrap(), key);
        create_conversation(&r.store, "writable", None, None).unwrap();
    }

    #[tokio::test]
    async fn a_delete_that_cannot_start_a_new_notebook_says_to_restart() {
        let r = rig();
        create_conversation(&r.store, "x", None, None).unwrap();
        let steps = Steps {
            wipe: |dir, _| {
                std::fs::remove_file(dir.join(crate::store::DB_FILE)).unwrap();
                Err(AppError::KeyStore("credential store busy".into()))
            },
            ..Steps::REAL
        };
        let err = run_with(&r, false, steps).await.unwrap_err();
        assert!(matches!(&err, AppError::Wiped(m) if m == MSG_DELETE_BROKEN));
        assert_eq!(err.kind(), "wiped");
        assert!(!err.to_string().contains("credential store busy"));
    }

    #[tokio::test]
    async fn models_that_cannot_be_removed_are_a_notice_on_a_finished_delete() {
        let r = rig();
        create_conversation(&r.store, "x", None, None).unwrap();
        r.model_file();
        let steps = Steps {
            remove_models: |_| Err(std::io::Error::other("Access is denied. (os error 5)")),
            ..Steps::REAL
        };
        let out = run_with(&r, true, steps).await.unwrap();
        assert_eq!(out.notice.as_deref(), Some(MSG_MODELS_STUCK));
        assert!(list_conversations(&r.store, None).unwrap().is_empty());
        // And a clean delete has no notice.
        let r = rig();
        assert_eq!(run_with(&r, true, Steps::REAL).await.unwrap().notice, None);
    }

    #[tokio::test]
    async fn kept_models_that_cannot_be_listed_are_a_notice_too() {
        let r = rig();
        create_conversation(&r.store, "x", None, None).unwrap();
        let steps = Steps {
            reregister: |_, _, _| Err(AppError::Io("disk error".into())),
            ..Steps::REAL
        };
        let out = run_with(&r, false, steps).await.unwrap();
        assert_eq!(out.notice.as_deref(), Some(MSG_MODELS_NOT_LISTED));
        assert!(list_conversations(&r.store, None).unwrap().is_empty());
    }

    #[test]
    fn only_one_delete_runs_at_a_time() {
        let streams = Arc::new(ActiveStreams::default());
        let first = streams.begin_delete().unwrap();
        assert!(streams.is_deleting());
        assert!(streams.begin_delete().is_none());
        drop(first);
        assert!(!streams.is_deleting());
        assert!(streams.begin_delete().is_some());
    }

    #[tokio::test]
    async fn no_reply_can_start_while_a_delete_runs() {
        let (_d, _k, store) = crate::store::testutil::fresh();
        let streams = Arc::new(ActiveStreams::default());
        let engine = FakeEngine::new(4096);
        let existing = create_conversation(&store, "page", None, None).unwrap();
        let guard = streams.begin_delete().unwrap();
        // A new page (no slot to claim yet) and an existing one are both refused.
        for conversation in [None, Some(existing)] {
            let r = service::send_message(
                &store,
                &engine,
                &streams,
                conversation,
                None,
                "hello",
                &[],
                false,
                false,
                None,
                Vec::new(),
            )
            .await;
            assert!(
                matches!(r, Err(AppError::Invalid(m)) if m == service::MSG_DELETING),
                "{conversation:?}"
            );
        }
        // Nothing was written.
        assert_eq!(list_conversations(&store, None).unwrap().len(), 1);
        drop(guard);
        service::send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "hello",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_late_title_is_not_written_while_a_delete_runs() {
        let (_d, _k, store) = crate::store::testutil::fresh();
        let streams = Arc::new(ActiveStreams::default());
        let engine = FakeEngine::new(4096);
        let ignore = |_: service::ChatStream| {};

        // Control: without a delete the page is named after its first reply.
        let p = service::send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "one",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let named = p.result.conversation_id;
        service::run_reply(&store, p, &ignore).await;
        assert_ne!(
            get_conversation(&store, named).unwrap().title,
            crate::chat::titles::DEFAULT_TITLE
        );

        // With the flag set after the reply started, the title is left alone.
        let p = service::send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "two",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let page = p.result.conversation_id;
        let guard = streams.begin_delete().unwrap();
        service::run_reply(&store, p, &ignore).await;
        assert_eq!(
            get_conversation(&store, page).unwrap().title,
            crate::chat::titles::DEFAULT_TITLE
        );
        drop(guard);
    }
}
