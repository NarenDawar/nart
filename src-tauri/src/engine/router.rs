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
//! - `loaded` (a plain mutex) is only held for short reads and swaps, never
//!   across an await, so the status line and `AppState::engine` never wait
//!   for a load.
//!
//! A page whose model file is gone, or whose remote engine was forgotten (or,
//! until the remote engine is built, any remote page), is refused with
//! "This page's model (<name>) isn't available." It is never served by
//! another model; `page_model` offers the default model instead, and taking
//! that offer adds a switch marker like any other switch.

use crate::catalog::{self, Catalog};
use crate::chat::service::ActiveStreams;
use crate::commands::first_run::{EnginePhase, EngineSlot};
use crate::engine::{Engine, EngineSource};
use crate::error::{AppError, Result};
use crate::library;
use crate::store::Store;
use crate::store::conversations::{
    ConversationId, ModelKind, SwitchMarker, get_engine_choice, insert_switch_marker,
    set_engine_choice,
};
use crate::store::models::{self, InstalledModel};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Refused switch: another page is writing with the loaded engine.
pub const MSG_SWITCH_BUSY: &str = "Another page is writing a reply with the model that is loaded now. Wait for it to finish, or stop it, then send again.";
/// Refused unload (a folder move): a page is writing.
pub const MSG_UNLOAD_BUSY: &str =
    "A reply is being written. Wait for it to finish, or stop it, then try again.";
/// `set_page_model` with a remote engine that is not saved.
pub const MSG_REMOTE_NOT_CONNECTED: &str =
    "That remote engine isn't connected. Choose a model on this computer instead.";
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
    /// False: the page opens read-only and shows `message`.
    pub available: bool,
    /// "This page's model (<name>) isn't available."
    pub message: Option<String>,
    /// Offered when the page's model is not available.
    pub fallback: Option<FallbackModel>,
}

/// Which local model and context size an engine was started with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadKey {
    pub model_id: i64,
    /// The size asked for (preset, else Settings); `None` is automatic.
    pub ctx_request: Option<u32>,
}

/// What a launcher needs to start a model.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchSpec {
    pub key: LoadKey,
    pub name: String,
    pub path: PathBuf,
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

struct Inner {
    launcher: OnceLock<Arc<dyn EngineLauncher>>,
    streams: Arc<ActiveStreams>,
    slot: Arc<EngineSlot>,
    switch: tokio::sync::Mutex<()>,
    loaded: Mutex<Option<Loaded>>,
    next_generation: AtomicU64,
    /// The model being loaded, for "Loading <model>…".
    loading: Mutex<Option<String>>,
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
}

/// The installed model a page uses (its own, else the default for a page
/// from before pages remembered their model), or why it cannot be used.
fn resolve(store: &Store, catalog: &Catalog, page: Option<ConversationId>) -> Result<Target> {
    let choice = match page {
        Some(c) => Some(get_engine_choice(store, c)?),
        None => None,
    };
    if let Some(ch) = &choice
        && ch.model_kind == ModelKind::Remote
    {
        // No remote engine is built yet (Tasks 10-11): every remote page,
        // forgotten engine or not, takes the plain read-only path.
        let name = ch
            .remote_model
            .clone()
            .unwrap_or_else(|| "a remote model".to_string());
        return Ok(Target::Unavailable { name });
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
            }),
        }
    }

    /// Sets how models are started. Only the first call has an effect.
    pub fn set_launcher(&self, launcher: Arc<dyn EngineLauncher>) {
        let _ = self.inner.launcher.set(launcher);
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
        let l = self.loaded()?;
        let Some(key) = l.key else {
            return Some(l.running.engine());
        };
        match resolve(store, &catalog::load(), page).ok()? {
            Target::Local { row, .. } if row.id == key.model_id => Some(l.running.engine()),
            _ => None,
        }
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
        // The dev model answers every page.
        if let Some(l) = self.loaded()
            && l.key.is_none()
        {
            self.mark(user, l.generation);
            return Ok(l.running.engine());
        }
        let catalog = catalog::load();
        let (row, name) = match resolve(store, &catalog, page)? {
            Target::Local { row, name } => (row, name),
            Target::Unavailable { name } => {
                return Err(AppError::EngineUnavailable(msg_unavailable(&name)));
            }
        };
        let key = LoadKey {
            model_id: row.id,
            ctx_request: crate::commands::settings::context_request(store, page),
        };
        let l = self.ensure(store, &catalog, key, &row, name, user).await?;
        Ok(l.running.engine())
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
            if self.inner.streams.engine_in_use(l.generation, user) {
                return Err(AppError::Invalid(MSG_SWITCH_BUSY.into()));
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
        };
        let l = self.ensure(store, &catalog, key, &row, name, None).await?;
        self.inner.slot.set(EnginePhase::Ready {
            cpu_only: l.cpu_only,
        });
        Ok(l.cpu_only)
    }

    /// Runs `f` with no engine loaded. `only`: unload only when that model
    /// is the loaded one. Refused with `busy` while a page writes with the
    /// engine that would be stopped. Returns `f`'s result and whether an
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
            if self.inner.streams.engine_in_use(l.generation, None) {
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

    /// Stops the loaded engine without waiting. Returns whether there was one.
    pub fn unload_now(&self) -> bool {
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

/// A page's model, whether it can be used, and what to offer if not.
pub fn page_model(store: &Store, catalog: &Catalog, c: ConversationId) -> Result<PageModel> {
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
        Target::Local { name, .. } => PageModel {
            place,
            model_id,
            name,
            available: true,
            message: None,
            fallback: None,
        },
        Target::Unavailable { name } => PageModel {
            place,
            model_id,
            message: Some(msg_unavailable(&name)),
            fallback: fallback(store, catalog, model_id),
            name,
            available: false,
        },
    })
}

/// Gives a page another model and notes the switch in the page. The engine
/// loads on the page's next send. Refused while a reply is being written on
/// that page. Choosing the model the page already uses adds no note; a page
/// with no messages yet gets no note either.
pub fn set_page_model(
    store: &Store,
    streams: &Arc<ActiveStreams>,
    catalog: &Catalog,
    c: ConversationId,
    target: ModelRef,
) -> Result<PageModel> {
    // Holding the page's slot keeps a send from starting mid-switch.
    let _slot = streams.reserve(c)?;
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
            let known: bool = store.conn().query_row(
                "SELECT EXISTS (SELECT 1 FROM remote_engines WHERE id = ?1)",
                [engine_id],
                |r| r.get(0),
            )?;
            if !known {
                return Err(AppError::Invalid(MSG_REMOTE_NOT_CONNECTED.into()));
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
    page_model(store, catalog, c)
}

#[cfg(test)]
#[path = "router_tests.rs"]
mod tests;
