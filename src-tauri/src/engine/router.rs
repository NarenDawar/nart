//! The engine router: which engine answers a page.
//!
//! Each page remembers its model (`conversations.model_kind` / `model_id`,
//! remote columns for a remote page). One local model is loaded at a time.
//! `EngineRouter::engine_for` returns the running engine when the page's
//! model (and the context size the page needs) is the one loaded, and
//! otherwise stops it and starts the page's model, once, however many pages
//! ask at the same moment.
//!
//! Locking (where the invariants live):
//! - `switch` (an async mutex) is held for every load, unload and "is this
//!   engine the right one" decision, so two pages can never both restart the
//!   engine, and a delete or a folder move never races a load.
//! - A page takes an engine while holding its stream slot
//!   (`ActiveStreams::reserve`); `engine_for` records the engine's generation
//!   in that slot. The engine is never stopped while another page's slot
//!   holds it: such a switch is refused with plain words. A page whose slot
//!   is held but that has not taken the engine yet (it waits for `switch`)
//!   does not block a switch; it is served after it, by the same rules.
//! - A blind comparison is one more user of the same rules: it holds the
//!   slot `COMPARE_SLOT` and takes the engine through `engine_for_model`,
//!   which goes through the same `ensure`. So it never stops a model a page
//!   is writing with, a page never stops the model it is writing with, and
//!   it may switch models between its own sides.
//! - `loaded` (a plain mutex) is only held for short reads and swaps, never
//!   across an await, so the status line and `AppState::engine` never wait
//!   for a load.
//!
//! A page whose model file is gone, or whose remote engine was forgotten, is
//! refused with "This page's model (<name>) isn't available." It is never
//! served by another model; `page_model` offers the default model instead,
//! and taking that offer adds a switch marker like any other switch.
//!
//! Remote pages (one saved remote engine at a time, `store::remote`):
//! - `engine_for` returns the remote engine, connected on first use from the
//!   saved row (its key is read here, inside Rust, and nowhere else) and
//!   kept until it is forgotten or replaced. It never loads, stops or waits
//!   for the local engine, and a failure is returned as it is: nothing ever
//!   falls back from remote to local, or the other way.
//! - Its context size is the server's (`/props`); the page's preset and the
//!   Settings context size do not apply.
//! - Whether it was reachable the last time it was asked is remembered, so
//!   a page can offer "switch this page to a model on this computer"
//!   (`use_local_for_page`) after it dropped.

use crate::catalog::{self, Catalog};
use crate::chat::service::{ActiveStreams, COMPARE_SLOT};
pub use crate::commands::chat::{PictureState, PictureStatus};
use crate::commands::first_run::{EnginePhase, EngineSlot};
use crate::compare::{COMPARE_LOADING_NAME, MSG_COMPARE_MODEL_UNAVAILABLE, MSG_COMPARE_RUNNING};
use crate::engine::remote::{self as remote_engine, RemoteEngine};
use crate::engine::{ChatMessage, ChatRequest, Engine, EngineSource, StreamEvent};
use crate::error::{AppError, Result};
use crate::library;
use crate::net::NetDoor;
use crate::store::Store;
use crate::store::conversations::{
    ConversationId, ModelKind, SwitchMarker, get_engine_choice, insert_switch_marker,
    set_engine_choice,
};
use crate::store::models::{self, InstalledModel};
use crate::store::remote as saved_remote;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Refused switch: another page is writing with the loaded engine.
pub const MSG_SWITCH_BUSY: &str = "Another page is writing a reply with the model that is loaded now. Wait for it to finish, or stop it, then send again.";
/// Refused switch: a comparison is writing with the loaded engine (and no
/// page is).
pub const MSG_SWITCH_COMPARE_BUSY: &str =
    "A comparison is using the loaded model. Wait for it to finish, or stop it, then send again.";
/// Refused unload (a folder move): a page is writing.
pub const MSG_UNLOAD_BUSY: &str =
    "A reply is being written. Wait for it to finish, or stop it, then try again.";
/// `set_page_model` with a remote engine that is not saved.
pub const MSG_REMOTE_NOT_CONNECTED: &str =
    "That remote engine isn't connected. Choose a model on this computer instead.";
/// `set_page_model` with a model the saved remote engine does not serve.
pub const MSG_REMOTE_OTHER_MODEL: &str = "Your remote engine doesn't offer that model now. Choose the model it offers, or a model on this computer.";
/// `use_local_for_page` with no usable model on this computer.
pub const MSG_NO_LOCAL_MODEL: &str = "There is no model on this computer to switch to. Download one in Settings, under Models, then try again.";
/// Forgetting or replacing the remote engine while it writes a reply.
pub const MSG_REMOTE_BUSY: &str = "A reply is being written with your remote engine. Wait for it to finish, or stop it, then try again.";
/// A local model with no name on record (it was removed before names were kept).
pub const UNKNOWN_MODEL_NAME: &str = "a model that was removed";
/// How long an unload waits for the old engine to exit, so its memory and
/// its file are released before the next one starts.
pub const ENGINE_EXIT_WAIT: Duration = Duration::from_secs(2);
/// The model size assumed for a model that is not in the catalog (its own
/// limit is not known); the automatic size is capped lower anyway.
pub const UNKNOWN_MODEL_MAX_CONTEXT: u32 = 32768;

/// "This page's model (<name>) isn't available."
pub fn msg_unavailable(name: &str) -> String {
    format!("This page's model ({name}) isn't available.")
}

/// "Use <name> instead"
pub fn use_instead_label(name: &str) -> String {
    format!("Use {name} instead")
}

/// The model a page should use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind")]
pub enum ModelRef {
    /// An installed model on this computer.
    #[serde(rename = "local")]
    Local {
        #[serde(rename = "modelId")]
        model_id: i64,
    },
    /// A model served by a saved remote engine.
    #[serde(rename = "remote")]
    Remote {
        #[serde(rename = "engineId")]
        engine_id: i64,
        model: String,
    },
}

/// Where a page's replies come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ModelPlace {
    Local,
    Remote,
}

/// The model a page can switch to when its own is not available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FallbackModel {
    pub model_id: i64,
    pub name: String,
    /// "Use <name> instead"
    pub label: String,
}

/// A page's model as the page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PageModel {
    pub place: ModelPlace,
    /// The installed model, for a local page (null: it follows the default
    /// model, a page from before pages remembered their model).
    pub model_id: Option<i64>,
    pub name: String,
    /// The model can think before it answers: false only for a catalog
    /// model marked so. Models from Hugging Face and remote models: true.
    pub thinks: bool,
    /// False: the page opens read-only and shows `message`.
    pub available: bool,
    /// "This page's model (<name>) isn't available.", or, for a remote page
    /// whose engine could not be reached last time, the plain reason (the
    /// page can still try again).
    pub message: Option<String>,
    /// Offered when the page's model is not available.
    pub fallback: Option<FallbackModel>,
    /// A remote page: whether its engine answered the last time it was
    /// asked (`null`: not asked yet since the app opened). Always `null`
    /// for a local page.
    pub reachable: Option<bool>,
}

/// Which local model and context size an engine was started with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadKey {
    pub model_id: i64,
    /// The size asked for (preset, else Settings); `None` is automatic.
    pub ctx_request: Option<u32>,
    /// The model's picture add-on is on disk, so the engine starts with it.
    pub vision: bool,
}

/// What a launcher needs to start a model.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchSpec {
    pub key: LoadKey,
    pub name: String,
    pub path: PathBuf,
    /// The picture add-on to start with, when it is on disk.
    pub projector: Option<PathBuf>,
    /// The model's own context limit (catalog), for the automatic size.
    pub model_max: u32,
    pub size_bytes: u64,
}

/// A started engine.
pub struct Launched {
    pub running: Arc<dyn RunningEngine>,
    /// It runs on the processor only.
    pub cpu_only: bool,
}

/// A running engine process (the sidecar supervisor, or a fake in tests).
#[async_trait]
pub trait RunningEngine: Send + Sync {
    fn engine(&self) -> Arc<dyn Engine>;
    /// Stops it without waiting.
    fn stop(&self);
    /// Stops it and waits up to `within` for it to exit. False if it had not.
    fn stop_and_wait(&self, within: Duration) -> bool;
    /// Resolves with the reason once it gave up restarting, or `None` once
    /// it was stopped.
    async fn gave_up(&self) -> Option<AppError>;
}

/// Starts a model. The app's launcher runs the sidecar through Plan 1's
/// supervisor; tests use fakes.
#[async_trait]
pub trait EngineLauncher: Send + Sync {
    async fn launch(&self, spec: &LaunchSpec) -> Result<Launched>;
}

#[async_trait]
impl RunningEngine for crate::engine::sidecar::Supervisor {
    fn engine(&self) -> Arc<dyn Engine> {
        crate::engine::sidecar::Supervisor::engine(self)
    }
    fn stop(&self) {
        crate::engine::sidecar::Supervisor::stop(self);
    }
    fn stop_and_wait(&self, within: Duration) -> bool {
        crate::engine::sidecar::Supervisor::stop_and_wait(self, within)
    }
    async fn gave_up(&self) -> Option<AppError> {
        self.gave_up_or_stopped()
            .await
            .then(|| self.give_up_error())
    }
}

#[derive(Clone)]
struct Loaded {
    /// `None`: a pinned engine (the debug-only dev model) that serves every page.
    key: Option<LoadKey>,
    generation: u64,
    running: Arc<dyn RunningEngine>,
    cpu_only: bool,
}

/// The connected remote engine.
#[derive(Clone)]
struct RemoteSlot {
    engine_id: i64,
    engine: Arc<RemoteEngine>,
}

/// Whether the remote engine answered the last time: `(engine id, reachable)`.
type Health = Arc<Mutex<Option<(i64, bool)>>>;

struct Inner {
    launcher: OnceLock<Arc<dyn EngineLauncher>>,
    streams: Arc<ActiveStreams>,
    slot: Arc<EngineSlot>,
    switch: tokio::sync::Mutex<()>,
    loaded: Mutex<Option<Loaded>>,
    next_generation: AtomicU64,
    /// The model being loaded, for "Loading <model>…".
    loading: Mutex<Option<String>>,
    /// The door remote requests go through (set once the notebook opens).
    door: OnceLock<Arc<NetDoor>>,
    /// The connected remote engine, if any.
    remote: Mutex<Option<RemoteSlot>>,
    /// One remote connection attempt at a time.
    remote_connect: tokio::sync::Mutex<()>,
    /// Bumped when the remote engine is forgotten or replaced, so a
    /// connection that was under way is not kept afterwards.
    remote_epoch: AtomicU64,
    health: Health,
}

/// See the module docs. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct EngineRouter {
    inner: Arc<Inner>,
}

/// What a page resolves to.
enum Target {
    Local {
        row: Box<InstalledModel>,
        name: String,
    },
    Unavailable {
        name: String,
    },
    /// The saved remote engine, serving `model`.
    Remote {
        engine_id: i64,
        model: String,
    },
}

/// The installed model a page uses (its own, else the default for a page
/// from before pages remembered their model), the remote engine it uses,
/// or why it cannot be used. A page created now (`None`) is always local.
fn resolve(store: &Store, catalog: &Catalog, page: Option<ConversationId>) -> Result<Target> {
    let choice = match page {
        Some(c) => Some(get_engine_choice(store, c)?),
        None => None,
    };
    if let Some(ch) = &choice
        && ch.model_kind == ModelKind::Remote
    {
        let name = ch
            .remote_model
            .clone()
            .unwrap_or_else(|| "a remote model".to_string());
        // Forgotten (the column is cleared with the row), or replaced by an
        // engine that serves another model: read-only, never another model.
        let row = match ch.remote_engine_id {
            Some(id) => saved_remote::get(store, id)?,
            None => None,
        };
        return Ok(match row {
            Some(r) if r.last_model.as_deref().is_none_or(|m| m == name) => Target::Remote {
                engine_id: r.id,
                model: name,
            },
            _ => Target::Unavailable { name },
        });
    }
    let id = match choice.and_then(|ch| ch.model_id) {
        Some(id) => id,
        None => match library::default_installed_id(store, catalog) {
            Some(id) => id,
            None => {
                return Ok(Target::Unavailable {
                    name: default_name(store, catalog),
                });
            }
        },
    };
    resolve_installed(store, catalog, id)
}

/// Installed model `id` if its file is there, else why it cannot be used
/// (never `Target::Remote`).
fn resolve_installed(store: &Store, catalog: &Catalog, id: i64) -> Result<Target> {
    match models::get(store, id) {
        Ok(row) => {
            let name = library::model_name(catalog, &row);
            if Path::new(&row.path).is_file() {
                Ok(Target::Local {
                    row: Box::new(row),
                    name,
                })
            } else {
                Ok(Target::Unavailable { name })
            }
        }
        Err(AppError::NotFound) => Ok(Target::Unavailable {
            name: library::deleted_model_name(store, id)
                .unwrap_or_else(|| UNKNOWN_MODEL_NAME.to_string()),
        }),
        Err(e) => Err(e),
    }
}

/// The name of the default model setting, for a page that follows it while
/// it is missing.
fn default_name(store: &Store, catalog: &Catalog) -> String {
    let raw: Option<String> =
        crate::store::settings::get(store, crate::commands::first_run::DEFAULT_MODEL_ID)
            .ok()
            .flatten();
    raw.and_then(|r| match r.strip_prefix("installed:") {
        Some(n) => n.parse::<i64>().ok().and_then(|id| {
            models::get(store, id)
                .ok()
                .map(|m| library::model_name(catalog, &m))
                .or_else(|| library::deleted_model_name(store, id))
        }),
        None => catalog.get(&r).map(|m| m.name.clone()),
    })
    .unwrap_or_else(|| "the default model".to_string())
}

/// The model to offer a page whose own is gone: the default, else the first
/// installed model whose file is there.
fn fallback(store: &Store, catalog: &Catalog, not: Option<i64>) -> Option<FallbackModel> {
    let installed = models::list_installed(store).ok()?;
    let usable = |m: &&InstalledModel| Path::new(&m.path).is_file() && Some(m.id) != not;
    let pick = library::default_installed_id(store, catalog)
        .and_then(|id| installed.iter().find(|m| m.id == id))
        .filter(usable)
        .or_else(|| installed.iter().find(usable))?;
    let name = library::model_name(catalog, pick);
    Some(FallbackModel {
        model_id: pick.id,
        label: use_instead_label(&name),
        name,
    })
}

impl EngineRouter {
    pub fn new(streams: Arc<ActiveStreams>, slot: Arc<EngineSlot>) -> Self {
        EngineRouter {
            inner: Arc::new(Inner {
                launcher: OnceLock::new(),
                streams,
                slot,
                switch: tokio::sync::Mutex::new(()),
                loaded: Mutex::new(None),
                next_generation: AtomicU64::new(1),
                loading: Mutex::new(None),
                door: OnceLock::new(),
                remote: Mutex::new(None),
                remote_connect: tokio::sync::Mutex::new(()),
                remote_epoch: AtomicU64::new(0),
                health: Arc::new(Mutex::new(None)),
            }),
        }
    }

    /// Sets how models are started. Only the first call has an effect.
    pub fn set_launcher(&self, launcher: Arc<dyn EngineLauncher>) {
        let _ = self.inner.launcher.set(launcher);
    }

    /// Sets the door remote requests go through. Only the first call has an effect.
    pub fn set_door(&self, door: Arc<NetDoor>) {
        let _ = self.inner.door.set(door);
    }

    // ------------------------------------------------------------ remote

    fn remote_slot(&self) -> Option<RemoteSlot> {
        self.inner
            .remote
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_health(&self, engine_id: i64, reachable: bool) {
        set_health(&self.inner.health, engine_id, reachable);
    }

    /// Whether remote engine `engine_id` answered the last time it was
    /// asked (`None`: not asked since the app opened).
    pub fn remote_reachable(&self, engine_id: i64) -> Option<bool> {
        match *self.inner.health.lock().unwrap_or_else(|e| e.into_inner()) {
            Some((id, r)) if id == engine_id => Some(r),
            _ => None,
        }
    }

    /// Makes `engine` (just connected and saved as `engine_id`) the remote
    /// engine, replacing any other.
    pub fn install_remote(&self, engine_id: i64, engine: RemoteEngine) {
        self.inner.remote_epoch.fetch_add(1, Ordering::SeqCst);
        *self.inner.remote.lock().unwrap_or_else(|e| e.into_inner()) = Some(RemoteSlot {
            engine_id,
            engine: Arc::new(engine),
        });
        self.set_health(engine_id, true);
    }

    /// Drops the remote engine (it was forgotten). A reply already being
    /// written with it is not cut off here; callers refuse while one is.
    pub fn drop_remote(&self) {
        self.inner.remote_epoch.fetch_add(1, Ordering::SeqCst);
        *self.inner.remote.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.inner.health.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// The remote engine for a page that uses `engine_id` serving `model`:
    /// the connected one, else a new connection from the saved row. Never
    /// touches the local engine.
    async fn remote_for(
        &self,
        store: &Store,
        engine_id: i64,
        model: &str,
    ) -> Result<Arc<dyn Engine>> {
        let unavailable = || AppError::EngineUnavailable(msg_unavailable(model));
        let serve = |slot: RemoteSlot| -> Result<Arc<dyn Engine>> {
            if slot.engine.model() != model {
                return Err(unavailable());
            }
            Ok(Arc::new(TrackedRemote {
                engine_id: slot.engine_id,
                inner: slot.engine,
                health: self.inner.health.clone(),
            }))
        };
        if let Some(slot) = self.remote_slot().filter(|s| s.engine_id == engine_id) {
            return serve(slot);
        }
        let _one = self.inner.remote_connect.lock().await;
        // Another page may have connected meanwhile.
        if let Some(slot) = self.remote_slot().filter(|s| s.engine_id == engine_id) {
            return serve(slot);
        }
        let epoch = self.inner.remote_epoch.load(Ordering::SeqCst);
        let door = self
            .inner
            .door
            .get()
            .cloned()
            .ok_or_else(|| AppError::Failed(crate::MSG_LOCKED.into()))?;
        let row = saved_remote::get(store, engine_id)?.ok_or_else(unavailable)?;
        let url = url::Url::parse(&row.url)
            .map_err(|_| AppError::Engine(remote_engine::MSG_NOT_COMPATIBLE.into()))?;
        let key = saved_remote::secret_of(store, engine_id)?;
        let engine = match RemoteEngine::connect(&url, key, door).await {
            Ok(e) => e,
            Err(e) => {
                if is_unreachable(&e) {
                    self.set_health(engine_id, false);
                }
                return Err(e);
            }
        };
        if self.inner.remote_epoch.load(Ordering::SeqCst) != epoch {
            // Forgotten or replaced while connecting: not kept.
            return Err(unavailable());
        }
        self.set_health(engine_id, true);
        if saved_remote::note_seen(store, engine_id, engine.model(), engine.context_size()).is_err()
        {
            crate::log_error!("could not note what the remote engine serves");
        }
        let slot = RemoteSlot {
            engine_id,
            engine: Arc::new(engine),
        };
        *self.inner.remote.lock().unwrap_or_else(|e| e.into_inner()) = Some(slot.clone());
        serve(slot)
    }

    fn loaded(&self) -> Option<Loaded> {
        self.inner
            .loaded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn take_loaded(&self) -> Option<Loaded> {
        self.inner
            .loaded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn set_loading(&self, name: Option<String>) {
        *self.inner.loading.lock().unwrap_or_else(|e| e.into_inner()) = name;
    }

    /// The loaded engine, whatever page it serves.
    pub fn current(&self) -> Option<Arc<dyn Engine>> {
        self.loaded().map(|l| l.running.engine())
    }

    /// The installed model loaded now (`None`: none, or the dev model).
    pub fn loaded_model(&self) -> Option<i64> {
        self.loaded().and_then(|l| l.key).map(|k| k.model_id)
    }

    /// The name of the model being loaded right now, if any.
    pub fn loading_name(&self) -> Option<String> {
        self.inner
            .loading
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The loaded engine if it is `page`'s model; never loads anything.
    pub fn loaded_for(
        &self,
        store: &Store,
        page: Option<ConversationId>,
    ) -> Option<Arc<dyn Engine>> {
        if page_is_remote(store, page).ok()? {
            return match resolve(store, &catalog::load(), page).ok()? {
                Target::Remote { engine_id, model } => self.remote_loaded_for(engine_id, &model),
                _ => None,
            };
        }
        let l = self.loaded()?;
        let Some(key) = l.key else {
            return Some(l.running.engine());
        };
        match resolve(store, &catalog::load(), page).ok()? {
            Target::Local { row, .. } if row.id == key.model_id => Some(l.running.engine()),
            _ => None,
        }
    }

    /// `loaded_for` for a remote page: the connected remote engine if it
    /// serves the page; never connects.
    fn remote_loaded_for(&self, engine_id: i64, model: &str) -> Option<Arc<dyn Engine>> {
        let slot = self
            .remote_slot()
            .filter(|s| s.engine_id == engine_id && s.engine.model() == model)?;
        Some(Arc::new(TrackedRemote {
            engine_id: slot.engine_id,
            inner: slot.engine,
            health: self.inner.health.clone(),
        }))
    }

    /// The engine that answers `page` (see the module docs). Call it while
    /// holding `page`'s stream slot (the chat service does): the page itself
    /// is then not counted as a writer that blocks the switch.
    pub async fn engine_for(
        &self,
        store: &Store,
        page: Option<ConversationId>,
    ) -> Result<Arc<dyn Engine>> {
        self.engine_for_as(store, page, true).await
    }

    /// `engine_for` for a caller that does not hold `page`'s slot (attaching
    /// a file, measuring room). `page` counts like any other page here: if
    /// it is writing a reply with the loaded engine, a switch is refused, so
    /// its own reply is never cut off.
    pub async fn engine_for_unslotted(
        &self,
        store: &Store,
        page: Option<ConversationId>,
    ) -> Result<Arc<dyn Engine>> {
        self.engine_for_as(store, page, false).await
    }

    async fn engine_for_as(
        &self,
        store: &Store,
        page: Option<ConversationId>,
        holds_slot: bool,
    ) -> Result<Arc<dyn Engine>> {
        // Only a caller holding the page's slot may mark it or be left out
        // of the "someone is writing" check.
        let user = page.filter(|_| holds_slot);
        let catalog = catalog::load();
        // A remote page is answered by its remote engine or not at all:
        // never by the dev model or any local one.
        if page_is_remote(store, page)? {
            return match resolve(store, &catalog, page)? {
                Target::Remote { engine_id, model } => {
                    self.remote_for(store, engine_id, &model).await
                }
                Target::Unavailable { name } | Target::Local { name, .. } => {
                    Err(AppError::EngineUnavailable(msg_unavailable(&name)))
                }
            };
        }
        // The dev model answers every local page.
        if let Some(l) = self.loaded()
            && l.key.is_none()
        {
            self.mark(user, l.generation);
            return Ok(l.running.engine());
        }
        let (row, name) = match resolve(store, &catalog, page)? {
            Target::Local { row, name } => (row, name),
            Target::Unavailable { name } => {
                return Err(AppError::EngineUnavailable(msg_unavailable(&name)));
            }
            // Only remote pages resolve to the remote engine (handled above).
            Target::Remote { model, .. } => {
                return Err(AppError::EngineUnavailable(msg_unavailable(&model)));
            }
        };
        let ctx_request = crate::commands::settings::context_request(store, page);
        self.serve_local(store, &catalog, &row, name, ctx_request, user)
            .await
    }

    /// The engine for installed model `model_id`, for a blind comparison
    /// that holds stream slot `slot` (`chat::service::COMPARE_SLOT`); call it
    /// only while holding that slot. Local models only: it never uses the
    /// remote engine. The context size is the one a new page would get. A
    /// missing row or file is refused with `MSG_COMPARE_MODEL_UNAVAILABLE`
    /// and no other model stands in.
    ///
    /// Blind: neither its errors nor the loading status name the model (the
    /// status shows `COMPARE_LOADING_NAME`).
    ///
    /// It shares `ensure` with pages, so the same rule holds both ways: a
    /// switch is refused (`MSG_SWITCH_BUSY`) while any other slot writes with
    /// the loaded engine (a page refused because of the comparison gets
    /// `MSG_SWITCH_COMPARE_BUSY`), and `slot` itself never blocks its own
    /// switch between sides. (A debug build's pinned dev model answers here too,
    /// as it answers every local page.)
    pub async fn engine_for_model(
        &self,
        store: &Store,
        model_id: i64,
        slot: ConversationId,
    ) -> Result<Arc<dyn Engine>> {
        let catalog = catalog::load();
        let row = match resolve_installed(store, &catalog, model_id)? {
            Target::Local { row, .. } => row,
            Target::Unavailable { .. } | Target::Remote { .. } => {
                return Err(AppError::EngineUnavailable(
                    MSG_COMPARE_MODEL_UNAVAILABLE.into(),
                ));
            }
        };
        let ctx_request = crate::commands::settings::context_request(store, None);
        // Blind: the loading status ("Loading <name>…") must not name it.
        let name = COMPARE_LOADING_NAME.to_string();
        self.serve_local(store, &catalog, &row, name, ctx_request, Some(slot))
            .await
    }

    /// Loads (or reuses) local model `row` at `ctx_request` through `ensure`
    /// and returns its engine. `user`: the slot the caller holds, if any.
    async fn serve_local(
        &self,
        store: &Store,
        catalog: &Catalog,
        row: &InstalledModel,
        name: String,
        ctx_request: Option<u32>,
        user: Option<ConversationId>,
    ) -> Result<Arc<dyn Engine>> {
        let key = LoadKey {
            model_id: row.id,
            ctx_request,
            vision: library::ready_addon(catalog, row).is_some(),
        };
        let l = self.ensure(store, catalog, key, row, name, user).await?;
        Ok(l.running.engine())
    }

    /// Why the engine of `generation` must not be stopped now, if a slot
    /// other than `except` writes with it: `compare` when only the
    /// comparison does (a page message would be false), else `page`.
    fn busy<'a>(
        &self,
        generation: u64,
        except: Option<ConversationId>,
        page: &'a str,
        compare: &'a str,
    ) -> Option<&'a str> {
        let users = self.inner.streams.engine_users(generation, except);
        if users.is_empty() {
            None
        } else if users.iter().all(|c| *c == COMPARE_SLOT) {
            Some(compare)
        } else {
            Some(page)
        }
    }

    /// Records that `page` took the engine of `generation` (if it holds its slot).
    fn mark(&self, page: Option<ConversationId>, generation: u64) {
        if let Some(c) = page {
            self.inner.streams.mark_engine(c, generation);
        }
    }

    /// Makes `key` the loaded engine, under the switch lock: returns the
    /// running one when it matches, else stops it (refused while a page other
    /// than `user` writes with it) and starts `row`. `user` is the page whose
    /// slot the caller holds, if any.
    async fn ensure(
        &self,
        store: &Store,
        catalog: &Catalog,
        key: LoadKey,
        row: &InstalledModel,
        name: String,
        user: Option<ConversationId>,
    ) -> Result<Loaded> {
        let _switch = self.inner.switch.lock().await;
        if let Some(l) = self.loaded() {
            if l.key.is_none() || l.key == Some(key) {
                self.mark(user, l.generation);
                return Ok(l);
            }
            if let Some(busy) =
                self.busy(l.generation, user, MSG_SWITCH_BUSY, MSG_SWITCH_COMPARE_BUSY)
            {
                return Err(AppError::Invalid(busy.into()));
            }
        }
        let launcher = self
            .inner
            .launcher
            .get()
            .cloned()
            .ok_or_else(|| AppError::EngineUnavailable(crate::MSG_NO_MODEL.into()))?;
        self.inner.slot.set(EnginePhase::Starting);
        self.set_loading(Some(name.clone()));
        self.unload_locked().await;
        let spec = LaunchSpec {
            key,
            name,
            path: PathBuf::from(&row.path),
            projector: library::ready_addon(catalog, row),
            model_max: library::catalog_entry_of(catalog, row)
                .map_or(UNKNOWN_MODEL_MAX_CONTEXT, |c| c.max_context),
            size_bytes: u64::try_from(row.size_bytes).unwrap_or(0),
        };
        let launched = launcher.launch(&spec).await;
        self.set_loading(None);
        let launched = match launched {
            Ok(l) => l,
            Err(e) => {
                self.inner.slot.set(EnginePhase::failed(&e));
                return Err(e);
            }
        };
        let l = self.install(Some(key), launched.running, launched.cpu_only);
        if models::touch_last_used(store, key.model_id).is_err() {
            crate::log_error!("could not note when the model was last used");
        }
        self.mark(user, l.generation);
        Ok(l)
    }

    /// Makes `running` the loaded engine, marks it ready and watches it.
    fn install(
        &self,
        key: Option<LoadKey>,
        running: Arc<dyn RunningEngine>,
        cpu_only: bool,
    ) -> Loaded {
        let generation = self.inner.next_generation.fetch_add(1, Ordering::SeqCst);
        let l = Loaded {
            key,
            generation,
            running: running.clone(),
            cpu_only,
        };
        let old = self
            .inner
            .loaded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(l.clone());
        if let Some(old) = old {
            old.running.stop();
        }
        self.inner.slot.set(EnginePhase::Ready { cpu_only });
        let me = self.clone();
        tokio::spawn(async move { me.follow_give_up(generation, running).await });
        l
    }

    /// Takes the loaded engine out and waits for it to exit. Call with the
    /// switch lock held.
    async fn unload_locked(&self) -> bool {
        let Some(old) = self.take_loaded() else {
            return false;
        };
        let exited =
            tokio::task::spawn_blocking(move || old.running.stop_and_wait(ENGINE_EXIT_WAIT))
                .await
                .unwrap_or(false);
        if !exited {
            crate::log_error!("the old engine did not exit in time");
        }
        true
    }

    /// Loads `model` (default: the default model), as at launch. Returns
    /// whether it runs on the processor only.
    pub async fn preload(&self, store: &Store, model: Option<i64>) -> Result<bool> {
        if let Some(l) = self.loaded()
            && l.key.is_none()
        {
            self.inner.slot.set(EnginePhase::Ready {
                cpu_only: l.cpu_only,
            });
            return Ok(l.cpu_only);
        }
        let catalog = catalog::load();
        let id = model
            .or_else(|| library::default_installed_id(store, &catalog))
            .ok_or_else(|| AppError::EngineUnavailable(crate::MSG_NO_MODEL.into()))?;
        let row = models::get(store, id).map_err(|e| match e {
            AppError::NotFound => AppError::EngineUnavailable(crate::MSG_NO_MODEL.into()),
            other => other,
        })?;
        let name = library::model_name(&catalog, &row);
        if !Path::new(&row.path).is_file() {
            return Err(AppError::EngineUnavailable(msg_unavailable(&name)));
        }
        let key = LoadKey {
            model_id: id,
            ctx_request: crate::commands::settings::context_request(store, None),
            vision: library::ready_addon(&catalog, &row).is_some(),
        };
        let l = self.ensure(store, &catalog, key, &row, name, None).await?;
        self.inner.slot.set(EnginePhase::Ready {
            cpu_only: l.cpu_only,
        });
        Ok(l.cpu_only)
    }

    /// Runs `f` with no engine loaded. `only`: unload only when that model
    /// is the loaded one. Refused with `busy` while a page writes with the
    /// engine that would be stopped (`MSG_COMPARE_RUNNING` when only a
    /// comparison does). Returns `f`'s result and whether an
    /// engine was unloaded. No page can load a model until `f` is done.
    pub async fn while_unloaded<T, F>(
        &self,
        only: Option<i64>,
        busy: &str,
        f: F,
    ) -> Result<(T, bool)>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let _switch = self.inner.switch.lock().await;
        let unload = match (self.loaded(), only) {
            (Some(l), None) => Some(l),
            (Some(l), Some(id)) if l.key.map(|k| k.model_id) == Some(id) => Some(l),
            _ => None,
        };
        if let Some(l) = &unload {
            if let Some(busy) = self.busy(l.generation, None, busy, MSG_COMPARE_RUNNING) {
                return Err(AppError::Invalid(busy.to_string()));
            }
            self.unload_locked().await;
            self.inner.slot.set(EnginePhase::None);
        }
        let r = tokio::task::spawn_blocking(f).await.map_err(|e| {
            crate::log_error!("a job with the engine stopped did not finish: {e}");
            AppError::Failed("That did not finish. Try again.".into())
        })??;
        Ok((r, unload.is_some()))
    }

    /// Makes `running` the engine for every page (the debug-only dev model).
    pub fn install_pinned(&self, running: Arc<dyn RunningEngine>, cpu_only: bool) -> u64 {
        self.install(None, running, cpu_only).generation
    }

    /// Stops the loaded engine without waiting, and lets go of the remote
    /// engine (delete all). Returns whether a local engine was loaded.
    pub fn unload_now(&self) -> bool {
        self.drop_remote();
        match self.take_loaded() {
            Some(l) => {
                l.running.stop();
                true
            }
            None => false,
        }
    }

    /// Stops the loaded engine and waits up to `within` for it to exit (the
    /// app is closing). Returns whether there was one.
    pub fn shutdown(&self, within: Duration) -> bool {
        let Some(l) = self.take_loaded() else {
            return false;
        };
        if !l.running.stop_and_wait(within) {
            crate::log_error!("the engine did not exit in time; Windows ends it with the app");
        }
        true
    }

    /// Waits until the engine of `generation` gives up (or is stopped).
    /// After a give-up it is taken out and the phase turns `Failed` with the
    /// reason, so the next send starts it again. A replaced engine changes
    /// nothing.
    pub async fn follow_give_up(&self, generation: u64, running: Arc<dyn RunningEngine>) {
        let Some(err) = running.gave_up().await else {
            return;
        };
        let retired = {
            let mut g = self.inner.loaded.lock().unwrap_or_else(|e| e.into_inner());
            if g.as_ref().is_some_and(|l| l.generation == generation) {
                g.take()
            } else {
                None
            }
        };
        if let Some(l) = retired {
            l.running.stop();
            self.inner.slot.set(EnginePhase::failed(&err));
        }
    }
}

/// `EngineSource` for the chat service: the router plus the store.
pub struct PageEngines {
    pub router: EngineRouter,
    pub store: Arc<Store>,
}

#[async_trait]
impl EngineSource for PageEngines {
    async fn engine_for(&self, page: Option<ConversationId>) -> Result<Arc<dyn Engine>> {
        self.router.engine_for(&self.store, page).await
    }
}

/// Whether `page` is a remote page (a page not created yet never is).
fn page_is_remote(store: &Store, page: Option<ConversationId>) -> Result<bool> {
    Ok(match page {
        Some(c) => get_engine_choice(store, c)?.model_kind == ModelKind::Remote,
        None => false,
    })
}

/// The remote engine could not be reached (as opposed to refusing the key
/// or not being a compatible engine). Remote failures are told apart by
/// their plain sentence (`engine::remote::MSG_*`), never by server text.
pub fn is_unreachable(e: &AppError) -> bool {
    matches!(e, AppError::Engine(m) if m == remote_engine::MSG_UNREACHABLE)
}

fn set_health(health: &Health, engine_id: i64, reachable: bool) {
    *health.lock().unwrap_or_else(|e| e.into_inner()) = Some((engine_id, reachable));
}

/// The remote engine as a page gets it: every answer (or failure to get
/// one) updates whether the engine is reachable, so the page can offer the
/// local switch after a drop. Otherwise it is the remote engine itself.
struct TrackedRemote {
    engine_id: i64,
    inner: Arc<RemoteEngine>,
    health: Health,
}

impl TrackedRemote {
    fn note<T>(&self, r: &Result<T>) {
        match r {
            Ok(_) => set_health(&self.health, self.engine_id, true),
            Err(e) if is_unreachable(e) => set_health(&self.health, self.engine_id, false),
            Err(_) => {}
        }
    }
}

#[async_trait]
impl Engine for TrackedRemote {
    fn context_size(&self) -> u32 {
        self.inner.context_size()
    }

    fn sees_pictures(&self) -> bool {
        self.inner.sees_pictures()
    }

    async fn uses_tools(&self) -> bool {
        self.inner.uses_tools().await
    }

    async fn count_tokens(&self, text: &str) -> Result<u32> {
        let r = self.inner.count_tokens(text).await;
        self.note(&r);
        r
    }

    async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32> {
        let r = self.inner.count_chat_tokens(msgs).await;
        self.note(&r);
        r
    }

    async fn stream(
        &self,
        req: ChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let r = self.inner.stream(req, tx, cancel).await;
        self.note(&r);
        r
    }
}

/// A page's model, whether it can be used, and what to offer if not. A
/// remote page whose engine dropped the last time stays usable (it may be
/// back) but says so, and offers the switch to this computer.
pub fn page_model(
    store: &Store,
    catalog: &Catalog,
    router: &EngineRouter,
    c: ConversationId,
) -> Result<PageModel> {
    let choice = get_engine_choice(store, c)?;
    let place = match choice.model_kind {
        ModelKind::Local => ModelPlace::Local,
        ModelKind::Remote => ModelPlace::Remote,
    };
    let model_id = match choice.model_kind {
        ModelKind::Local => choice.model_id,
        ModelKind::Remote => None,
    };
    Ok(match resolve(store, catalog, Some(c))? {
        Target::Local { row, name } => PageModel {
            place,
            model_id,
            name,
            thinks: library::catalog_entry_of(catalog, &row).is_none_or(|c| c.thinks),
            available: true,
            message: None,
            fallback: None,
            reachable: None,
        },
        Target::Remote { engine_id, model } => {
            let reachable = router.remote_reachable(engine_id);
            let down = reachable == Some(false);
            PageModel {
                place,
                model_id,
                name: model,
                thinks: true,
                available: true,
                message: down.then(|| remote_engine::MSG_UNREACHABLE.to_string()),
                fallback: if down {
                    fallback(store, catalog, None)
                } else {
                    None
                },
                reachable,
            }
        }
        Target::Unavailable { name } => PageModel {
            place,
            model_id,
            message: Some(msg_unavailable(&name)),
            fallback: fallback(store, catalog, model_id),
            name,
            thinks: true,
            available: false,
            reachable: None,
        },
    })
}

/// What a picture on `page` (None: a new page) would meet. A local model with
/// its add-on on disk is ready; without the add-on it offers the download;
/// anything else says plainly why pictures cannot be sent there.
pub fn picture_status(
    store: &Store,
    catalog: &Catalog,
    page: Option<ConversationId>,
) -> Result<PictureStatus> {
    Ok(match resolve(store, catalog, page)? {
        Target::Local { row, name } => {
            match library::catalog_entry_of(catalog, &row).and_then(|c| c.projector.as_ref()) {
                Some(projector) => {
                    if library::ready_addon(catalog, &row).is_some() {
                        PictureStatus {
                            state: PictureState::Ready,
                            model_id: Some(row.id),
                            model_name: name,
                            addon_bytes: None,
                            message: None,
                        }
                    } else {
                        PictureStatus {
                            state: PictureState::NeedsAddon,
                            model_id: Some(row.id),
                            model_name: name,
                            addon_bytes: Some(projector.size_bytes),
                            message: None,
                        }
                    }
                }
                None => PictureStatus {
                    state: PictureState::Unable,
                    model_id: Some(row.id),
                    message: Some(format!(
                        "{name} can't see pictures. Pick a model that can, such as Qwen3.5, to send this."
                    )),
                    model_name: name,
                    addon_bytes: None,
                },
            }
        }
        Target::Remote { model, .. } => PictureStatus {
            state: PictureState::Unable,
            model_id: None,
            model_name: model,
            addon_bytes: None,
            message: Some(
                "Pictures work with models on this computer, not with a remote engine.".into(),
            ),
        },
        Target::Unavailable { name } => PictureStatus {
            state: PictureState::Unable,
            model_id: None,
            message: Some(msg_unavailable(&name)),
            model_name: name,
            addon_bytes: None,
        },
    })
}

/// Gives a page another model and notes the switch in the page. The engine
/// loads on the page's next send. Refused while a reply is being written on
/// that page. Choosing the model the page already uses adds no note; a page
/// with no messages yet gets no note either. A remote model must be the one
/// the saved remote engine serves.
pub fn set_page_model(
    store: &Store,
    router: &EngineRouter,
    catalog: &Catalog,
    c: ConversationId,
    target: ModelRef,
) -> Result<PageModel> {
    // Holding the page's slot keeps a send from starting mid-switch.
    let _slot = router.inner.streams.reserve(c)?;
    let mut choice = get_engine_choice(store, c)?;
    let (same, to, place) = match &target {
        ModelRef::Local { model_id } => {
            let row = models::get(store, *model_id).map_err(|e| match e {
                AppError::NotFound => AppError::Invalid(library::MSG_NOT_INSTALLED.into()),
                other => other,
            })?;
            if !Path::new(&row.path).is_file() {
                return Err(AppError::Invalid(library::MSG_FILE_MISSING.into()));
            }
            // A page from before pages remembered their model uses the default.
            let current = choice
                .model_id
                .or_else(|| library::default_installed_id(store, catalog));
            let same = choice.model_kind == ModelKind::Local && current == Some(row.id);
            choice.model_kind = ModelKind::Local;
            choice.model_id = Some(row.id);
            choice.remote_engine_id = None;
            choice.remote_model = None;
            (same, library::model_name(catalog, &row), ModelKind::Local)
        }
        ModelRef::Remote { engine_id, model } => {
            let Some(row) = saved_remote::get(store, *engine_id)? else {
                return Err(AppError::Invalid(MSG_REMOTE_NOT_CONNECTED.into()));
            };
            if row.last_model.as_deref() != Some(model.as_str()) {
                return Err(AppError::Invalid(MSG_REMOTE_OTHER_MODEL.into()));
            }
            let same = choice.model_kind == ModelKind::Remote
                && choice.remote_engine_id == Some(*engine_id)
                && choice.remote_model.as_deref() == Some(model.as_str());
            // The local id is kept, so switching back needs no lookup.
            choice.model_kind = ModelKind::Remote;
            choice.remote_engine_id = Some(*engine_id);
            choice.remote_model = Some(model.clone());
            (same, model.clone(), ModelKind::Remote)
        }
    };
    set_engine_choice(store, c, &choice)?;
    if !same {
        insert_switch_marker(
            store,
            c,
            &SwitchMarker {
                switch: "model".into(),
                to,
                place: place.as_str().into(),
            },
        )?;
    }
    page_model(store, catalog, router, c)
}

/// "Switch this page to a model on this computer": the page gets the
/// default local model (else the first one on this computer), with a switch
/// marker in its transcript. Only ever the person's click; nothing calls
/// this on its own.
pub fn use_local_for_page(
    store: &Store,
    router: &EngineRouter,
    catalog: &Catalog,
    c: ConversationId,
) -> Result<PageModel> {
    let Some(local) = fallback(store, catalog, None) else {
        return Err(AppError::Invalid(MSG_NO_LOCAL_MODEL.into()));
    };
    set_page_model(
        store,
        router,
        catalog,
        c,
        ModelRef::Local {
            model_id: local.model_id,
        },
    )
}

/// Whether a page that uses the remote engine is writing a reply now. A
/// comparison (`COMPARE_SLOT`) only uses local models, and is not a page.
pub fn remote_reply_in_flight(store: &Store, streams: &ActiveStreams) -> bool {
    streams
        .active_conversations()
        .into_iter()
        .filter(|c| *c != COMPARE_SLOT)
        .any(|c| page_is_remote(store, Some(c)).unwrap_or(false))
}

#[cfg(test)]
#[path = "router_tests.rs"]
mod tests;
