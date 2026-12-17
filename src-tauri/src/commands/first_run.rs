//! First run and key recovery: what the app should show at launch, the
//! hardware check, the guided model download, the updates question, the
//! speed check, and starting fresh after the database key was lost.
//!
//! The logic is in plain functions over `Store` / `NetDoor` / `Engine` so it
//! can be tested without Tauri; the commands only unwrap app state.
//!
//! Settings keys: `update_checks` (bool, default false), `default_model_id`
//! (a catalog id, or `installed:<id>` for a model not in the catalog; see
//! `library::default_installed_id`), `calibration` (`Calibration`).

use crate::catalog::{self, Catalog, CatalogModel, CatalogRole};
use crate::commands::settings::{engine_cpu_only, remember_engine_cpu_only};
use crate::engine::calibrate::{self, Calibration};
use crate::engine::context::choose_context_size_with;
use crate::engine::router::{EngineLauncher, LaunchSpec, Launched};
use crate::engine::sidecar::{MSG_CPU_ONLY, Supervisor, small_batches_for};
use crate::error::{AppError, Result};
use crate::hardware::{self, Recommendation};
use crate::net::download::{DownloadProgress, download_file, human_bytes};
use crate::net::{NetDoor, Purpose};
use crate::store::key::KeySource;
use crate::store::models::{self, InstalledModel};
use crate::store::{OpenOutcome, Store, settings};
use crate::{AppState, MSG_NO_MODEL, OpenState};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub const UPDATE_CHECKS: &str = "update_checks";
pub const DEFAULT_MODEL_ID: &str = "default_model_id";
pub const CALIBRATION: &str = "calibration";

/// What the user types to confirm starting fresh.
pub const RESET_WORD: &str = "RESET";

/// Free space kept on top of the file itself, so the drive is not filled to
/// the last byte.
const DISK_MARGIN: u64 = 64 * 1024 * 1024;

// ---------------------------------------------------------------- status

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum AppStatusKind {
    /// The database exists but its key is gone: show the recovery screen.
    KeyMissing,
    /// The database exists but the stored key does not unlock it: show the
    /// recovery screen, saying the key does not match.
    WrongKey,
    /// The notebook is locked with a passphrase: show the unlock screen.
    /// Nothing else has been opened or started.
    Locked,
    /// No model is installed yet: show first run.
    NeedsSetup,
    /// A default model is installed (or the dev hook is set): show the chat.
    Ready,
    /// The database could not be opened for another reason.
    CannotOpen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct AppStatus {
    pub kind: AppStatusKind,
    /// For `cannot_open`: what went wrong, in plain words.
    pub message: Option<String>,
}

/// The default model, when it is chosen, installed and its file is present.
/// It may be a catalog model or any installed one (`installed:<id>`, such
/// as a Hugging Face download).
pub fn default_model(store: &Store, catalog: &Catalog) -> Result<Option<InstalledModel>> {
    match crate::library::default_installed_id(store, catalog) {
        Some(id) => Ok(Some(models::get(store, id)?)),
        None => Ok(None),
    }
}

/// What the app should show now.
pub fn status(state: &AppState) -> AppStatus {
    let plain = |kind| AppStatus {
        kind,
        message: None,
    };
    match state.open_state() {
        OpenState::KeyMissing => plain(AppStatusKind::KeyMissing),
        OpenState::WrongKey => plain(AppStatusKind::WrongKey),
        OpenState::Locked => plain(AppStatusKind::Locked),
        // The raw reason is in the log (see `AppState::try_open`), not here.
        OpenState::Failed(_) => AppStatus {
            kind: AppStatusKind::CannotOpen,
            message: Some(MSG_CANNOT_OPEN.into()),
        },
        OpenState::NotOpened => AppStatus {
            kind: AppStatusKind::CannotOpen,
            message: Some("The notebook is still opening. Try again in a moment.".into()),
        },
        OpenState::Opened => {
            if state.dev_model.load(std::sync::atomic::Ordering::SeqCst) {
                return plain(AppStatusKind::Ready);
            }
            let ready = state
                .store()
                .and_then(|s| default_model(&s, &catalog::load()))
                .is_ok_and(|m| m.is_some());
            plain(if ready {
                AppStatusKind::Ready
            } else {
                AppStatusKind::NeedsSetup
            })
        }
    }
}

/// Shown when the notebook could not be opened for a reason other than a
/// missing key (another program holds the file, a disk error, damage).
pub const MSG_CANNOT_OPEN: &str = "Your notebook could not be opened just now. Another program may be using its file. Try again in a moment. If it still won't open, close every window of the app and open it again.";

/// `status`, but a failed open is tried again first, so "Try again" on the
/// screen really retries.
pub fn refresh_status(state: &AppState) -> AppStatus {
    if matches!(state.open_state(), OpenState::Failed(_)) {
        state.try_open();
    }
    status(state)
}

/// What to show at launch: the recovery screen, first run, or the chat.
/// After a failed open it tries to open the notebook again.
#[tauri::command]
#[specta::specta]
pub fn app_status(app: AppHandle, state: State<'_, AppState>) -> AppStatus {
    let status = refresh_status(&state);
    // A retry may have opened the database just now; the status line needs
    // the network door's activity from here on.
    crate::commands::privacy::ensure_net_forwarder(&app, &state);
    status
}

// -------------------------------------------------------------- hardware

/// A catalog entry as the first-run screens show it.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelCard {
    pub id: String,
    pub name: String,
    pub blurb: String,
    pub size_bytes: u64,
    pub license: String,
    pub params_b: f32,
    /// The model has a picture add-on it can download.
    pub sees_pictures: bool,
    /// The picture add-on's download size, when the model has one.
    pub addon_bytes: Option<u64>,
}

impl From<&CatalogModel> for ModelCard {
    fn from(m: &CatalogModel) -> Self {
        ModelCard {
            id: m.id.clone(),
            name: m.name.clone(),
            blurb: m.blurb.clone(),
            size_bytes: m.size_bytes,
            license: m.license.clone(),
            params_b: m.params_b,
            sees_pictures: m.projector.is_some(),
            addon_bytes: m.projector.as_ref().map(|p| p.size_bytes),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HardwareView {
    /// One plain sentence about this PC.
    pub summary: String,
    pub recommendation: Recommendation,
    /// The recommended model's card.
    pub recommended: ModelCard,
    /// The other models, for "Choose another".
    pub alternatives: Vec<ModelCard>,
    /// Free space where models are saved; null when it could not be read.
    pub free_disk_bytes: Option<u64>,
}

pub fn hardware_view(hw: &hardware::HardwareInfo, catalog: &Catalog) -> HardwareView {
    let recommendation = hardware::recommend(hw, catalog);
    let recommended = catalog
        .get(&recommendation.model_id)
        .unwrap_or_else(|| catalog.default_model());
    HardwareView {
        summary: hardware::summary(hw),
        recommended: recommended.into(),
        alternatives: catalog
            .models
            .iter()
            .filter(|m| m.id != recommended.id && m.role != CatalogRole::Library)
            .map(ModelCard::from)
            .collect(),
        recommendation,
        free_disk_bytes: hw.free_disk_bytes,
    }
}

/// Reads this PC's hardware and suggests a model.
#[tauri::command]
#[specta::specta]
pub async fn hardware_report(state: State<'_, AppState>) -> Result<HardwareView> {
    let dir = state.models_dir()?;
    let hw = tauri::async_runtime::spawn_blocking(move || hardware::detect(&dir))
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
    Ok(hardware_view(&hw, &catalog::load()))
}

// -------------------------------------------------------------- download

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Running,
    /// Paused by the user; the partial file is kept for resuming.
    Paused,
    Done,
    Error,
}

/// The `setup://download` event.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SetupDownload {
    pub model_id: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: f64,
    pub state: DownloadState,
    /// For `error`: what happened and what to do, in plain words.
    pub message: Option<String>,
}

impl tauri_specta::Event for SetupDownload {
    const NAME: &'static str = "setup://download";
}

/// Bytes already on disk from an earlier, unfinished download.
fn partial_bytes(dest: &Path) -> u64 {
    std::fs::metadata(dest.with_extension("part"))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// Refuses to start when the drive is known to be too full. An unknown
/// figure (`None`) never blocks: the download's own disk-full error covers it.
pub fn check_space(model: &CatalogModel, dest: &Path, free: Option<u64>) -> Result<()> {
    let Some(free) = free else {
        return Ok(());
    };
    let still = model.size_bytes.saturating_sub(partial_bytes(dest));
    if free < still + DISK_MARGIN {
        return Err(AppError::DiskFull(format!(
            "{} needs about {} of free space and this drive has {}. Free up some space, then try again.",
            model.name,
            human_bytes(still + DISK_MARGIN),
            human_bytes(free)
        )));
    }
    Ok(())
}

/// Downloads `model` into `models_dir` (resuming a partial file), checks it,
/// registers it and makes it the default. Nothing is registered unless the
/// file arrived whole and matched its checksum. A model that is already
/// installed is not fetched again.
pub async fn download_model(
    store: &Store,
    door: &NetDoor,
    model: &CatalogModel,
    models_dir: &Path,
    free_disk: Option<u64>,
    progress: impl Fn(DownloadProgress) + Send,
    cancel: CancellationToken,
) -> Result<i64> {
    download_model_as(
        store, door, model, models_dir, free_disk, true, progress, cancel,
    )
    .await
}

/// `download_model`, where `make_default` says whether the model becomes the
/// default. First run makes it the default; the library does not, because
/// there the person chooses that separately.
#[allow(clippy::too_many_arguments)]
pub async fn download_model_as(
    store: &Store,
    door: &NetDoor,
    model: &CatalogModel,
    models_dir: &Path,
    free_disk: Option<u64>,
    make_default: bool,
    progress: impl Fn(DownloadProgress) + Send,
    cancel: CancellationToken,
) -> Result<i64> {
    let dest = models_dir.join(&model.file);
    if let Some(m) = models::list_installed(store)?
        .into_iter()
        .find(|m| m.file == model.file && Path::new(&m.path).is_file())
    {
        if make_default {
            settings::set(store, DEFAULT_MODEL_ID, &model.id)?;
        }
        return Ok(m.id);
    }
    check_space(model, &dest, free_disk)?;
    let path = download_file(
        door,
        &model.url,
        Purpose::ModelDownload,
        &dest,
        &model.sha256,
        progress,
        cancel,
    )
    .await?;
    let id = register(store, model, &path)?;
    if make_default {
        settings::set(store, DEFAULT_MODEL_ID, &model.id)?;
    }
    Ok(id)
}

fn register(store: &Store, model: &CatalogModel, path: &Path) -> Result<i64> {
    models::register_installed(
        store,
        InstalledModel {
            id: 0,
            source: model.source().into(),
            repo: model.repo.clone(),
            file: model.file.clone(),
            quant: quant_of(&model.file),
            size_bytes: i64::try_from(model.size_bytes).unwrap_or(i64::MAX),
            license: Some(model.license.clone())
                .filter(|l| !l.eq_ignore_ascii_case(crate::library::hf::UNKNOWN_LICENSE)),
            path: path.to_string_lossy().into_owned(),
            sha256: model.sha256.clone(),
            installed_at: 0,
            last_used: None,
        },
    )
}

/// "Qwen3.5-4B-Q4_K_M.gguf" -> "Q4_K_M".
fn quant_of(file: &str) -> Option<String> {
    crate::library::hf::quant_label(file)
}

/// The message shown when a download stops with an error. Raw network
/// details stay out of it.
pub fn download_error_text(e: &AppError) -> String {
    match e {
        AppError::Network(_) => "Could not reach the download server. Check that this computer is online, then try again. The download picks up where it stopped.".into(),
        AppError::DiskFull(_) | AppError::ChecksumMismatch => e.to_string(),
        AppError::Io(_) => "The model could not be saved on this drive. Check that the drive has free space and is not read-only, then try again.".into(),
        _ => "The download stopped because of a problem on this computer. Try again.".into(),
    }
}

fn emit_download<R: Runtime>(app: &AppHandle<R>, ev: SetupDownload) {
    let _ = app.emit(<SetupDownload as tauri_specta::Event>::NAME, ev);
}

/// Starts (or resumes) downloading `model_id`. Progress and the outcome
/// arrive as `setup://download` events; listen before calling. Calling it
/// while a download runs does nothing.
#[tauri::command]
#[specta::specta]
pub async fn start_model_download(
    app: AppHandle,
    state: State<'_, AppState>,
    model_id: String,
) -> Result<()> {
    let catalog = catalog::load();
    let model = catalog
        .get(&model_id)
        .cloned()
        .ok_or_else(|| AppError::Invalid("That model is not in the list.".into()))?;
    spawn_download(app, &state, model, true)
}

/// Starts downloading `model` in the background and reports through
/// `setup://download`. Does nothing while a download already runs.
/// `make_default` is passed on to `download_model_as`.
pub fn spawn_download(
    app: AppHandle,
    state: &AppState,
    model: CatalogModel,
    make_default: bool,
) -> Result<()> {
    let store = state.store()?;
    let door = state.door()?;
    let models_dir = state.models_dir()?;
    let cancel = {
        let mut slot = state.download.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|t| !t.is_cancelled()) {
            return Ok(());
        }
        let t = CancellationToken::new();
        *slot = Some(t.clone());
        t
    };
    tauri::async_runtime::spawn(async move {
        let free = hardware::free_disk_bytes(&models_dir);
        let id = model.id.clone();
        let total = model.size_bytes;
        let progress = {
            let app = app.clone();
            let id = id.clone();
            move |p: DownloadProgress| {
                emit_download(
                    &app,
                    SetupDownload {
                        model_id: id.clone(),
                        downloaded: p.downloaded,
                        total: p.total.or(Some(total)),
                        bytes_per_sec: p.bytes_per_sec,
                        state: DownloadState::Running,
                        message: None,
                    },
                )
            }
        };
        let r = download_model_as(
            &store,
            &door,
            &model,
            &models_dir,
            free,
            make_default,
            progress,
            cancel.clone(),
        )
        .await;
        let done_bytes = partial_bytes(&models_dir.join(&model.file));
        let (state_kind, message, downloaded) = match &r {
            Ok(_) => (DownloadState::Done, None, total),
            Err(AppError::Cancelled) => (DownloadState::Paused, None, done_bytes),
            Err(e) => (
                DownloadState::Error,
                Some(download_error_text(e)),
                done_bytes,
            ),
        };
        {
            let st = app.state::<AppState>();
            let mut slot = st.download.lock().unwrap_or_else(|e| e.into_inner());
            *slot = None;
        }
        emit_download(
            &app,
            SetupDownload {
                model_id: id,
                downloaded,
                total: Some(total),
                bytes_per_sec: 0.0,
                state: state_kind,
                message,
            },
        );
    });
    Ok(())
}

/// Deletes the unfinished `.part` file of `model`, if any.
pub fn discard_partial(model: &CatalogModel, models_dir: &Path) -> Result<()> {
    match std::fs::remove_file(models_dir.join(&model.file).with_extension("part")) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Throws away a paused or failed download (the user chose another model),
/// so no large unfinished file is left behind. Refused while it runs.
#[tauri::command]
#[specta::specta]
pub fn discard_partial_download(state: State<'_, AppState>, model_id: String) -> Result<()> {
    let running = state
        .download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| !t.is_cancelled());
    if running {
        return Err(AppError::Invalid(
            "The download is still running. Pause it first.".into(),
        ));
    }
    if model_id.starts_with(catalog::HF_ID_PREFIX) {
        return crate::library::hf::discard_partial(&state.models_dir()?, &model_id);
    }
    let catalog = catalog::load();
    let model = catalog
        .get(&model_id)
        .ok_or_else(|| AppError::Invalid("That model is not in the list.".into()))?;
    discard_partial(model, &state.models_dir()?)
}

/// Pauses the download. The part already on disk is kept; starting the
/// download again picks up from there.
#[tauri::command]
#[specta::specta]
pub fn cancel_model_download(state: State<'_, AppState>) {
    if let Some(t) = state
        .download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        t.cancel();
    }
}

// --------------------------------------------------------------- updates

/// Whether the app may check for updates on its own. Off unless turned on.
pub fn update_checks_enabled(store: &Store) -> Result<bool> {
    Ok(settings::get::<bool>(store, UPDATE_CHECKS)?.unwrap_or(false))
}

/// Saves whether the app may check for updates on its own.
pub fn set_update_checks_enabled(store: &Store, enabled: bool) -> Result<()> {
    settings::set(store, UPDATE_CHECKS, &enabled)
}

#[tauri::command]
#[specta::specta]
pub fn get_update_checks(state: State<'_, AppState>) -> Result<bool> {
    update_checks_enabled(&*state.store()?)
}

/// Saves the answer to "Check for updates automatically?". Only the setting
/// is stored here; the checking itself comes later.
#[tauri::command]
#[specta::specta]
pub fn set_update_checks(state: State<'_, AppState>, enabled: bool) -> Result<()> {
    set_update_checks_enabled(&*state.store()?, enabled)
}

// ---------------------------------------------------------------- engine

/// Where the model engine is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EnginePhase {
    #[default]
    None,
    Starting,
    Ready {
        cpu_only: bool,
    },
    Failed {
        /// The engine program is missing or was refused (antivirus).
        blocked: bool,
        message: String,
    },
}

impl EnginePhase {
    pub fn failed(e: &AppError) -> Self {
        EnginePhase::Failed {
            blocked: matches!(e, AppError::EngineBlocked(_)),
            message: e.to_string(),
        }
    }
}

/// The engine phase, shared, with a way to wait for it to change.
#[derive(Default)]
pub struct EngineSlot(watch::Sender<EnginePhase>);

impl EngineSlot {
    pub fn get(&self) -> EnginePhase {
        self.0.borrow().clone()
    }

    pub fn set(&self, p: EnginePhase) {
        self.0.send_replace(p);
    }

    /// Marks the engine as starting unless it already is (or is ready).
    /// Returns true when the caller should start it.
    pub fn begin_start(&self) -> bool {
        self.0.send_if_modified(|p| match p {
            EnginePhase::Starting | EnginePhase::Ready { .. } => false,
            _ => {
                *p = EnginePhase::Starting;
                true
            }
        })
    }

    /// Waits until the engine is ready (returns whether it runs on the
    /// processor only) or has failed (returns its error).
    pub async fn wait_ready(&self, cancel: &CancellationToken) -> Result<bool> {
        let mut rx = self.0.subscribe();
        loop {
            let phase = rx.borrow_and_update().clone();
            match phase {
                EnginePhase::Ready { cpu_only } => return Ok(cpu_only),
                EnginePhase::Failed { blocked, message } => {
                    return Err(if blocked {
                        AppError::EngineBlocked(message)
                    } else {
                        AppError::EngineUnavailable(message)
                    });
                }
                EnginePhase::None => {
                    return Err(AppError::EngineUnavailable(MSG_NO_MODEL.into()));
                }
                EnginePhase::Starting => {}
            }
            tokio::select! {
                _ = cancel.cancelled() => return Err(AppError::Cancelled),
                r = rx.changed() => if r.is_err() {
                    return Err(AppError::EngineUnavailable(MSG_NO_MODEL.into()));
                },
            }
        }
    }
}

/// Loads `model` (`None`: the default model) in the background through the
/// router: on the graphics chip first, then once more on the processor if
/// that fails. Does nothing while a start is already under way or the
/// engine is ready. Pages load their own model when they send.
pub fn start_engine<R: Runtime>(app: AppHandle<R>, model: Option<i64>) {
    if !app.state::<AppState>().engine_slot.begin_start() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let r = async {
            let store = state.store()?;
            state.router.preload(&store, model).await
        }
        .await;
        if let Err(e) = r {
            state.engine_slot.set(EnginePhase::failed(&e));
        }
    });
}

/// Starts models with Plan 1's supervisor: the bundled `llama-server`
/// sidecar, with the context size chosen for this PC (or the one asked for).
pub struct SidecarLauncher<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> SidecarLauncher<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        SidecarLauncher { app }
    }
}

#[async_trait::async_trait]
impl<R: Runtime> EngineLauncher for SidecarLauncher<R> {
    async fn launch(&self, spec: &LaunchSpec) -> Result<Launched> {
        let state = self.app.state::<AppState>();
        let store = state.store()?;
        let dir = state.models_dir()?;
        let hw = tauri::async_runtime::spawn_blocking(move || hardware::detect(&dir))
            .await
            .map_err(|e| AppError::Io(e.to_string()))?;
        let ctx =
            choose_context_size_with(spec.model_max, spec.size_bytes, &hw, spec.key.ctx_request);
        let small_batches = small_batches_for(&hw, engine_cpu_only(&store));
        let bundled = Supervisor::bundled_binary(&self.app)?;
        let cuda = crate::engine::builds::cuda_installed(&crate::engine::builds::cuda_dir(
            state.data_dir()?,
        ));
        let (binary, kind) = crate::engine::sidecar::choose_binary(
            &bundled,
            cuda.as_deref(),
            &hw,
            crate::commands::settings::engine_cuda_failed(&store),
        );
        let (sup, cpu_only, kind) = crate::engine::sidecar::with_cuda_fallback(
            kind == crate::engine::sidecar::EngineKind::Cuda,
            |layers| {
                Supervisor::start_with_binary(
                    &binary,
                    &spec.path,
                    spec.projector.as_deref(),
                    ctx,
                    layers,
                    small_batches,
                )
            },
            |layers| {
                Supervisor::start_with_binary(
                    &bundled,
                    &spec.path,
                    spec.projector.as_deref(),
                    ctx,
                    layers,
                    small_batches,
                )
            },
            |e| {
                crate::log_error!("the faster engine did not start, using the standard one: {e}");
                if crate::commands::settings::remember_engine_cuda_failed(&store).is_err() {
                    crate::log_error!("could not save that the faster engine failed");
                }
            },
        )
        .await?;
        state.engine_on_cuda.store(
            kind == crate::engine::sidecar::EngineKind::Cuda,
            std::sync::atomic::Ordering::SeqCst,
        );
        note_gpu_finding(&store, &sup);
        Ok(Launched {
            running: Arc::new(sup),
            cpu_only,
        })
    }
}

/// If the server said it found no usable graphics chip, remembers that so
/// the next launch uses the processor's small batches. The running server is
/// not relaunched just for this.
fn note_gpu_finding(store: &Store, sup: &Supervisor) {
    if sup.saw_no_usable_gpu()
        && !engine_cpu_only(store)
        && remember_engine_cpu_only(store).is_err()
    {
        crate::log_error!("could not save that this PC has no usable graphics chip");
    }
    // A graphics chip that works now (a new driver, a card added): normal
    // batches again from the next launch.
    if sup.saw_gpu_offload()
        && engine_cpu_only(store)
        && crate::commands::settings::forget_engine_cpu_only(store).is_err()
    {
        crate::log_error!("could not save that the graphics chip works again");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum EnginePhaseKind {
    None,
    Starting,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub phase: EnginePhaseKind,
    /// A plain line to show: why it failed, or that it runs on the processor.
    pub message: Option<String>,
    pub cpu_only: bool,
    /// Failed because the engine program was missing or refused (antivirus).
    pub blocked: bool,
}

pub fn engine_status_of(p: &EnginePhase) -> EngineStatus {
    match p {
        EnginePhase::None => EngineStatus {
            phase: EnginePhaseKind::None,
            message: None,
            cpu_only: false,
            blocked: false,
        },
        EnginePhase::Starting => EngineStatus {
            phase: EnginePhaseKind::Starting,
            message: None,
            cpu_only: false,
            blocked: false,
        },
        EnginePhase::Ready { cpu_only } => EngineStatus {
            phase: EnginePhaseKind::Ready,
            message: cpu_only.then(|| MSG_CPU_ONLY.to_string()),
            cpu_only: *cpu_only,
            blocked: false,
        },
        EnginePhase::Failed { blocked, message } => EngineStatus {
            phase: EnginePhaseKind::Failed,
            message: Some(message.clone()),
            cpu_only: false,
            blocked: *blocked,
        },
    }
}

/// "Loading <model>…", the engine note while a model loads.
pub fn msg_loading(name: &str) -> String {
    format!("Loading {name}\u{2026}")
}

/// `engine_status_of`, with the name of the model being loaded.
pub fn engine_status_now(state: &AppState) -> EngineStatus {
    let mut st = engine_status_of(&state.engine_slot.get());
    if st.phase == EnginePhaseKind::Starting {
        st.message = state.router.loading_name().map(|n| msg_loading(&n));
    }
    st
}

/// Whether the model is loading (and which), ready (and on what) or failed.
#[tauri::command]
#[specta::specta]
pub fn engine_status(state: State<'_, AppState>) -> EngineStatus {
    engine_status_now(&state)
}

/// Tries to load the default model again after a failure.
#[tauri::command]
#[specta::specta]
pub fn retry_engine(app: AppHandle) {
    start_engine(app, None);
}

// ----------------------------------------------------------- calibration

/// One cancellable job at a time. Starting a new one cancels the old one
/// (React StrictMode runs effects twice in development), and a job clears
/// only its own token when it ends.
#[derive(Default)]
pub struct TokenSlot {
    next: std::sync::atomic::AtomicU64,
    current: std::sync::Mutex<Option<(u64, CancellationToken)>>,
}

impl TokenSlot {
    pub fn begin(&self) -> (u64, CancellationToken) {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let token = CancellationToken::new();
        let old = self
            .current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace((id, token.clone()));
        if let Some((_, t)) = old {
            t.cancel();
        }
        (id, token)
    }

    pub fn end(&self, id: u64) {
        let mut g = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|(cur, _)| *cur == id) {
            *g = None;
        }
    }

    pub fn cancel(&self) {
        if let Some((_, t)) = self
            .current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            t.cancel();
        }
    }

    pub fn is_active(&self) -> bool {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
}

/// Loads the default model if needed, then times a short reply (about
/// 10 s). `cancel_calibration` skips it; the model keeps loading.
#[tauri::command]
#[specta::specta]
pub async fn run_calibration(app: AppHandle, state: State<'_, AppState>) -> Result<Calibration> {
    let (id, cancel) = state.calibration.begin();
    start_engine(app.clone(), None);
    let r = async {
        let cpu_only = state.engine_slot.wait_ready(&cancel).await?;
        let engine = state.engine()?;
        let mut c = calibrate::run(&*engine, cancel).await?;
        c.cpu_only = cpu_only;
        let store = state.store()?;
        // The speed is of the model that was loaded (the default, unless a
        // page switched it meanwhile). A model not in the catalog has no size
        // on record, so the estimates then assume the default model's.
        let catalog = catalog::load();
        c.model_params_b = state
            .router
            .loaded_model()
            .and_then(|id| models::get(&store, id).ok())
            .and_then(|m| crate::library::catalog_entry_of(&catalog, &m).map(|cm| cm.params_b));
        settings::set(&store, CALIBRATION, &c)?;
        Ok(c)
    }
    .await;
    state.calibration.end(id);
    r
}

/// Skips the speed check.
#[tauri::command]
#[specta::specta]
pub fn cancel_calibration(state: State<'_, AppState>) {
    state.calibration.cancel();
}

// ------------------------------------------------------------ key loss

/// Registers catalog model files already in `models_dir` (a file only gets
/// its final name after its checksum matched, and its size is checked
/// again here). The catalog default wins as the default model.
pub fn reregister_models(store: &Store, models_dir: &Path, catalog: &Catalog) -> Result<usize> {
    let mut found = 0;
    let mut models: Vec<&CatalogModel> = catalog.models.iter().collect();
    // The default role last, then the fallback, so a library model is the
    // default only when neither of those is on disk.
    models.sort_by_key(|m| match m.role {
        CatalogRole::Library => 0,
        CatalogRole::Fallback => 1,
        CatalogRole::Default => 2,
    });
    for m in models {
        let path = models_dir.join(&m.file);
        let ok = std::fs::metadata(&path).is_ok_and(|md| md.is_file() && md.len() == m.size_bytes);
        if ok {
            register(store, m, &path)?;
            settings::set(store, DEFAULT_MODEL_ID, &m.id)?;
            found += 1;
        }
    }
    Ok(found)
}

/// Deletes the database that can no longer be unlocked, creates a new one
/// and registers the model files that are still on disk.
pub fn start_fresh(dir: &Path, keys: &dyn KeySource, catalog: &Catalog) -> Result<Store> {
    Store::wipe(dir, keys)?;
    match Store::open_or_create(dir, keys)? {
        OpenOutcome::Opened(s) => {
            reregister_models(&s, &dir.join("models"), catalog)?;
            Ok(s)
        }
        OpenOutcome::KeyMissing | OpenOutcome::WrongKey => Err(AppError::Failed(
            "A new notebook could not be created. Close the app, open it again and try again."
                .into(),
        )),
    }
}

/// Shown when the locked notebook could not be replaced.
pub const MSG_RESET_FAILED: &str = "The locked notebook could not be deleted. Close every other window of the app, then try again.";

/// "Start fresh" on the recovery screen (the key is missing or does not
/// match). `confirmation` must be RESET.
/// Downloaded models are kept.
#[tauri::command]
#[specta::specta]
pub fn reset_after_key_loss(
    app: AppHandle,
    state: State<'_, AppState>,
    confirmation: String,
) -> Result<()> {
    if confirmation.trim() != RESET_WORD {
        return Err(AppError::Invalid(format!(
            "Type {RESET_WORD} to confirm, then try again."
        )));
    }
    if !matches!(
        state.open_state(),
        OpenState::KeyMissing | OpenState::WrongKey | OpenState::Locked
    ) {
        return Err(AppError::Invalid(
            "Your notebook opened normally, so there is nothing to reset.".into(),
        ));
    }
    let dir: PathBuf = state.data_dir()?.to_path_buf();
    let keys = state.keys()?;
    let store = start_fresh(&dir, &*keys, &catalog::load()).map_err(|e| {
        // The detail is for the log; the screen gets plain words.
        crate::log_error!("start fresh failed: {e:?}");
        AppError::Failed(MSG_RESET_FAILED.into())
    })?;
    state.set_store(Arc::new(store))?;
    crate::commands::privacy::ensure_net_forwarder(&app, &state);
    if status(&state).kind == AppStatusKind::Ready {
        start_engine(app, None);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tests::door;
    use crate::store::key::MemoryKeySource;
    use crate::store::testutil::open;
    use httpmock::prelude::*;
    use sha2::{Digest, Sha256};
    use url::Url;

    fn bytes(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    fn model_for(server: &MockServer, body: &[u8], sha: Option<&str>) -> CatalogModel {
        let mut m = catalog::load().default_model().clone();
        m.url = Url::parse(&server.url("/m.gguf")).unwrap();
        m.sha256 = sha.map_or_else(|| hex::encode(Sha256::digest(body)), str::to_string);
        m.size_bytes = body.len() as u64;
        m
    }

    async fn serve(body: &[u8]) -> MockServer {
        let server = MockServer::start_async().await;
        let body = body.to_vec();
        server
            .mock_async(move |when, then| {
                when.method(GET).path("/m.gguf");
                then.status(200).body(body);
            })
            .await;
        server
    }

    #[tokio::test]
    async fn successful_download_registers_model_and_sets_default() {
        let (d, store, door) = door();
        let body = bytes(4000);
        let server = serve(&body).await;
        let m = model_for(&server, &body, None);
        let dir = d.path().join("models");
        let id = download_model(
            &store,
            &door,
            &m,
            &dir,
            Some(u64::MAX / 2),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let all = models::list_installed(&store).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, id);
        assert_eq!(all[0].file, m.file);
        assert_eq!(all[0].quant.as_deref(), Some("Q4_K_M"));
        assert_eq!(std::fs::read(&all[0].path).unwrap(), body);
        assert_eq!(
            settings::get::<String>(&store, DEFAULT_MODEL_ID).unwrap(),
            Some(m.id.clone())
        );
    }

    #[tokio::test]
    async fn failed_download_registers_nothing() {
        let (d, store, door) = door();
        let body = bytes(3000);
        let server = serve(&body).await;
        let m = model_for(&server, &body, Some(&"0".repeat(64)));
        let dir = d.path().join("models");
        let err = download_model(
            &store,
            &door,
            &m,
            &dir,
            None,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ChecksumMismatch));
        assert!(models::list_installed(&store).unwrap().is_empty());
        assert_eq!(
            settings::get::<String>(&store, DEFAULT_MODEL_ID).unwrap(),
            None
        );
        assert!(!dir.join(&m.file).exists());

        // Offline: also nothing registered, and the message is plain.
        let mut offline = m.clone();
        offline.url = Url::parse("http://127.0.0.1:1/m.gguf").unwrap();
        let err = download_model(
            &store,
            &door,
            &offline,
            &dir,
            None,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::Network(_)));
        assert!(models::list_installed(&store).unwrap().is_empty());
        let text = download_error_text(&err);
        assert!(text.contains("online") && text.contains("try again"));
        assert!(!text.contains('(') && !text.contains("127.0.0.1"));
    }

    #[test]
    fn app_status_reports_key_missing() {
        let s = AppState::default();
        s.set_open_state(OpenState::KeyMissing);
        assert_eq!(status(&s).kind, AppStatusKind::KeyMissing);

        // Opened with no model: first run. With a default model: ready.
        let d = tempfile::tempdir().unwrap();
        let keys = MemoryKeySource::default();
        let s = AppState::default();
        let store = Arc::new(open(d.path(), &keys));
        s.set_store(store.clone()).unwrap();
        assert_eq!(status(&s).kind, AppStatusKind::NeedsSetup);
        let cm = catalog::load().default_model().clone();
        let file = d.path().join(&cm.file);
        std::fs::write(&file, b"x").unwrap();
        register(&store, &cm, &file).unwrap();
        settings::set(&store, DEFAULT_MODEL_ID, &cm.id).unwrap();
        assert_eq!(status(&s).kind, AppStatusKind::Ready);
        // The file went missing: back to first run, never a broken chat.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(status(&s).kind, AppStatusKind::NeedsSetup);

        let s = AppState::default();
        s.set_open_state(OpenState::Failed(
            "Error code 26: file is not a database".into(),
        ));
        let st = status(&s);
        assert_eq!(st.kind, AppStatusKind::CannotOpen);
        let m = st.message.unwrap();
        assert!(m.contains("Try again"), "{m}");
        assert!(!m.contains("Error code") && !m.contains("database") && !m.contains('('));
        assert!(!m.contains("restart the computer"), "{m}");
    }

    /// A data folder copied from another PC: a key exists here but does not
    /// unlock the file. The recovery screen shows (never "try again"
    /// forever), and starting fresh works from there.
    #[test]
    fn a_key_that_does_not_match_leads_to_the_recovery_screen() {
        let d = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeySource::default());
        drop(open(d.path(), &*keys));
        keys.store(&crate::store::key::DbKey::generate().unwrap())
            .unwrap();
        let s = AppState::default();
        s.set_location(d.path().to_path_buf(), keys.clone());
        s.try_open();
        assert_eq!(s.open_state(), OpenState::WrongKey);
        assert_eq!(refresh_status(&s).kind, AppStatusKind::WrongKey);
        assert!(s.store().is_err());

        let s2 = start_fresh(d.path(), &*keys, &catalog::load()).unwrap();
        assert!(
            crate::store::conversations::list_conversations(&s2, None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn try_again_after_a_failed_open_really_opens() {
        let d = tempfile::tempdir().unwrap();
        let s = AppState::default();
        s.set_location(d.path().to_path_buf(), Arc::new(MemoryKeySource::default()));
        s.set_open_state(OpenState::Failed("the file was in use".into()));
        assert_eq!(status(&s).kind, AppStatusKind::CannotOpen);
        assert_eq!(refresh_status(&s).kind, AppStatusKind::NeedsSetup);
        assert!(s.store().is_ok());
    }

    #[test]
    fn a_new_calibration_cancels_the_old_one_and_clears_its_own_token() {
        let slot = TokenSlot::default();
        let (a, ta) = slot.begin();
        let (b, tb) = slot.begin();
        assert!(
            ta.is_cancelled(),
            "the first run is cancelled by the second"
        );
        assert!(!tb.is_cancelled());
        slot.end(a); // the old run ending must not clear the new one
        assert!(slot.is_active());
        slot.end(b);
        assert!(!slot.is_active());
        let (_, tc) = slot.begin();
        slot.cancel();
        assert!(tc.is_cancelled());
        assert!(!slot.is_active());
    }

    #[test]
    fn choosing_another_model_deletes_the_partial_file() {
        let d = tempfile::tempdir().unwrap();
        let m = catalog::load().default_model().clone();
        let part = d.path().join(&m.file).with_extension("part");
        std::fs::write(&part, [1u8; 100]).unwrap();
        discard_partial(&m, d.path()).unwrap();
        assert!(!part.exists());
        // Nothing there is fine too.
        discard_partial(&m, d.path()).unwrap();
    }

    #[test]
    fn dev_hook_counts_as_ready() {
        let d = tempfile::tempdir().unwrap();
        let keys = MemoryKeySource::default();
        let s = AppState::default();
        s.set_store(Arc::new(open(d.path(), &keys))).unwrap();
        s.dev_model.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(status(&s).kind, AppStatusKind::Ready);
    }

    #[test]
    fn update_checks_default_off() {
        let d = tempfile::tempdir().unwrap();
        let keys = MemoryKeySource::default();
        let store = open(d.path(), &keys);
        assert!(!update_checks_enabled(&store).unwrap());
        settings::set(&store, UPDATE_CHECKS, &true).unwrap();
        assert!(update_checks_enabled(&store).unwrap());
    }

    #[tokio::test]
    async fn unknown_free_space_does_not_block_the_download() {
        let (d, store, door) = door();
        let body = bytes(2000);
        let server = serve(&body).await;
        let m = model_for(&server, &body, None);
        download_model(
            &store,
            &door,
            &m,
            &d.path().join("models"),
            None,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(models::list_installed(&store).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn too_little_free_space_names_the_space_needed_and_fetches_nothing() {
        let (d, store, door) = door();
        let server = MockServer::start_async().await;
        let hit = server
            .mock_async(|when, then| {
                when.method(GET).path("/m.gguf");
                then.status(200).body("x");
            })
            .await;
        let mut m = catalog::load().default_model().clone();
        m.url = Url::parse(&server.url("/m.gguf")).unwrap();
        let err = download_model(
            &store,
            &door,
            &m,
            &d.path().join("models"),
            Some(1 << 30),
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        let AppError::DiskFull(_) = &err else {
            panic!("expected DiskFull, got {err:?}");
        };
        let text = download_error_text(&err);
        assert!(text.contains("2.6 GB"), "{text}");
        assert!(text.contains("1.0 GB"), "{text}");
        assert!(text.contains("Free up some space"), "{text}");
        assert_eq!(hit.calls_async().await, 0);
        assert!(models::list_installed(&store).unwrap().is_empty());
    }

    #[test]
    fn space_check_counts_what_is_already_downloaded() {
        let d = tempfile::tempdir().unwrap();
        let mut m = catalog::load().default_model().clone();
        m.size_bytes = 1000 << 20;
        let dest = d.path().join(&m.file);
        assert!(check_space(&m, &dest, Some(500 << 20)).is_err());
        std::fs::write(dest.with_extension("part"), vec![0u8; 600 << 20]).unwrap();
        assert!(check_space(&m, &dest, Some(500 << 20)).is_ok());
        assert!(check_space(&m, &dest, None).is_ok());
    }

    #[tokio::test]
    async fn paused_download_resumes_from_where_it_stopped() {
        let (d, store, door) = door();
        let body = bytes(5000);
        let server = MockServer::start_async().await;
        let m = model_for(&server, &body, None);
        let dir = d.path().join("models");
        let dest = dir.join(&m.file);

        // Pause: cancelling keeps what arrived and registers nothing.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = download_model(&store, &door, &m, &dir, None, |_| {}, cancel)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Cancelled));
        assert!(models::list_installed(&store).unwrap().is_empty());

        // Simulate the first 1200 bytes having arrived before the pause.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dest.with_extension("part"), &body[..1200]).unwrap();
        let rest = body[1200..].to_vec();
        let ranged = server
            .mock_async(move |when, then| {
                when.method(GET)
                    .path("/m.gguf")
                    .header("range", "bytes=1200-");
                then.status(206)
                    .header("content-range", "bytes 1200-4999/5000")
                    .body(rest);
            })
            .await;
        download_model(
            &store,
            &door,
            &m,
            &dir,
            None,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        ranged.assert_async().await;
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(models::list_installed(&store).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_installed_model_is_not_fetched_again() {
        let (d, store, door) = door();
        let body = bytes(1000);
        let server = serve(&body).await;
        let m = model_for(&server, &body, None);
        let dir = d.path().join("models");
        let a = download_model(
            &store,
            &door,
            &m,
            &dir,
            None,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let b = download_model(
            &store,
            &door,
            &m,
            &dir,
            None,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(a, b);
        assert_eq!(models::list_installed(&store).unwrap().len(), 1);
    }

    #[test]
    fn disk_and_checksum_errors_keep_their_own_words() {
        let full = AppError::DiskFull("About 1.2 GB more is needed.".into());
        assert!(download_error_text(&full).contains("1.2 GB"));
        assert!(download_error_text(&AppError::ChecksumMismatch).contains("damaged"));
        let io = download_error_text(&AppError::Io("Access is denied. (os error 5)".into()));
        assert!(!io.contains("os error"));
    }

    #[test]
    fn hardware_view_lists_the_recommended_model_and_the_others() {
        let hw = hardware::HardwareInfo {
            gpus: vec![],
            total_ram_bytes: 16 << 30,
            available_ram_bytes: 12 << 30,
            free_disk_bytes: None,
            cpu_name: "Test".into(),
            cpu_threads: 8,
        };
        let c = catalog::load();
        let v = hardware_view(&hw, &c);
        assert_eq!(v.recommended.id, c.default_model().id);
        assert_eq!(v.recommendation.model_id, v.recommended.id);
        assert!(v.alternatives.iter().all(|m| m.id != v.recommended.id));
        let first_run_models = c
            .models
            .iter()
            .filter(|m| m.role != CatalogRole::Library)
            .count();
        assert_eq!(v.alternatives.len(), first_run_models - 1);
        assert!(v.summary.starts_with("Your PC has"));
        assert_eq!(v.free_disk_bytes, None);
    }

    #[tokio::test]
    async fn waiting_for_the_engine_reports_a_blocked_engine() {
        let slot = EngineSlot::default();
        assert!(slot.begin_start());
        assert!(!slot.begin_start());
        let cancel = CancellationToken::new();
        let waiter = slot.wait_ready(&cancel);
        slot.set(EnginePhase::failed(&AppError::EngineBlocked(
            crate::engine::sidecar::msg_engine_blocked(),
        )));
        assert!(matches!(waiter.await, Err(AppError::EngineBlocked(_))));
        let st = engine_status_of(&slot.get());
        assert!(st.blocked);
        assert!(st.message.unwrap().contains("Antivirus"));
        // A failed start can be tried again.
        assert!(slot.begin_start());
    }

    #[tokio::test]
    async fn waiting_for_the_engine_can_be_skipped_and_reports_processor_mode() {
        let slot = EngineSlot::default();
        slot.set(EnginePhase::Starting);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            slot.wait_ready(&cancel).await,
            Err(AppError::Cancelled)
        ));
        slot.set(EnginePhase::Ready { cpu_only: true });
        assert!(slot.wait_ready(&CancellationToken::new()).await.unwrap());
        let st = engine_status_of(&slot.get());
        assert_eq!(st.message.as_deref(), Some(MSG_CPU_ONLY));
    }

    #[test]
    fn the_engine_note_names_the_model_being_loaded() {
        let s = AppState::default();
        s.engine_slot.set(EnginePhase::Starting);
        // Nothing named yet: no note.
        assert_eq!(engine_status_now(&s).message, None);
        assert_eq!(msg_loading("Qwen3.5 4B"), "Loading Qwen3.5 4B\u{2026}");
        assert!(!msg_loading("x").contains('\u{2014}'));
    }

    #[test]
    fn chat_says_the_model_is_loading_while_it_starts() {
        let s = AppState::default();
        s.engine_slot.set(EnginePhase::Starting);
        assert!(
            matches!(s.engine(), Err(AppError::EngineUnavailable(m)) if m == crate::MSG_LOADING)
        );
    }

    #[test]
    fn starting_fresh_keeps_downloaded_models() {
        let d = tempfile::tempdir().unwrap();
        let keys = MemoryKeySource::default();
        {
            let s = open(d.path(), &keys);
            crate::store::conversations::create_conversation(&s, "old page", None, None).unwrap();
        }
        keys.delete().unwrap();
        assert!(matches!(
            Store::open_or_create(d.path(), &keys).unwrap(),
            OpenOutcome::KeyMissing
        ));
        // A small catalog whose default file is on disk.
        let mut c = catalog::load();
        for m in &mut c.models {
            m.size_bytes = 10;
        }
        let models_dir = d.path().join("models");
        std::fs::create_dir_all(&models_dir).unwrap();
        let def = c.default_model().clone();
        std::fs::write(models_dir.join(&def.file), [7u8; 10]).unwrap();
        // A partial or wrong-size file is not registered.
        std::fs::write(models_dir.join(&c.fallback_model().file), [7u8; 3]).unwrap();

        let s = start_fresh(d.path(), &keys, &c).unwrap();
        assert!(
            crate::store::conversations::list_conversations(&s, None)
                .unwrap()
                .is_empty()
        );
        let installed = models::list_installed(&s).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].file, def.file);
        assert!(models_dir.join(&def.file).exists());
        assert_eq!(
            settings::get::<String>(&s, DEFAULT_MODEL_ID).unwrap(),
            Some(def.id)
        );
        assert!(keys.load().unwrap().is_some());
    }

    #[test]
    fn a_library_model_is_the_default_only_when_no_first_run_model_is_on_disk() {
        let d = tempfile::tempdir().unwrap();
        let c = catalog::load();
        let lib = c
            .models
            .iter()
            .find(|m| m.role == CatalogRole::Library)
            .unwrap()
            .clone();
        let dir = d.path().join("models");
        std::fs::create_dir_all(&dir).unwrap();
        for m in [&lib, c.fallback_model()] {
            std::fs::write(dir.join(&m.file), vec![1u8; m.size_bytes as usize % 7 + 1]).unwrap();
        }
        let (_d, _k, s) = crate::store::testutil::fresh();
        // Sizes must match the catalog for a file to count.
        let mut c2 = c.clone();
        for m in &mut c2.models {
            m.size_bytes = m.size_bytes % 7 + 1;
        }
        assert_eq!(reregister_models(&s, &dir, &c2).unwrap(), 2);
        assert_eq!(
            settings::get::<String>(&s, DEFAULT_MODEL_ID).unwrap(),
            Some(c.fallback_model().id.clone())
        );
    }

    #[test]
    fn quant_is_read_from_the_file_name() {
        assert_eq!(
            quant_of("Qwen3.5-4B-Q4_K_M.gguf").as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(quant_of("model.gguf"), None);
    }
}
