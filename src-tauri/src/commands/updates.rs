//! Update commands: check, show what was found, install. The logic lives in
//! `crate::updater`; these unwrap app state and keep one install at a time.

use crate::error::{AppError, Result};
use crate::updater::{self, UpdateView};
use crate::{AppState, commands};
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use url::Url;

/// The `update://progress` event, while the installer downloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

impl tauri_specta::Event for UpdateProgress {
    const NAME: &'static str = "update://progress";
}

/// How long after launch the automatic check waits, so it never competes
/// with opening the notebook and loading the model.
const LAUNCH_DELAY: Duration = Duration::from_secs(30);

/// Checks once and remembers what it found (or that nothing is newer).
async fn run_check(state: &AppState) -> Result<Option<UpdateView>> {
    let door = state.door()?;
    let store = state.store()?;
    let url = Url::parse(updater::MANIFEST_URL).expect("manifest URL is valid");
    let found = updater::check(&door, &url, &updater::current_version()).await?;
    updater::record_check(&store, updater::now_secs())?;
    let view = found.as_ref().map(UpdateView::from);
    *state.update.lock().unwrap_or_else(|e| e.into_inner()) = found;
    Ok(view)
}

/// "Check now": one check, whether or not automatic checks are on. It shows
/// in the network log like every request.
#[tauri::command]
#[specta::specta]
pub async fn check_for_update(state: State<'_, AppState>) -> Result<Option<UpdateView>> {
    run_check(&state).await
}

/// The update the last check found, if any.
#[tauri::command]
#[specta::specta]
pub fn available_update(state: State<'_, AppState>) -> Option<UpdateView> {
    state
        .update
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(UpdateView::from)
}

/// Clears `update_installing` and the streams' closing flag when an install
/// attempt ends without exiting.
struct InstallingFlag<'a>(&'a AppState);

impl Drop for InstallingFlag<'_> {
    fn drop(&mut self) {
        self.0.active_streams.set_closing(false);
        self.0.update_installing.store(false, Ordering::SeqCst);
    }
}

/// A model download is running (a paused one holds a cancelled token).
fn model_downloading(state: &AppState) -> bool {
    state
        .download
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|t| !t.is_cancelled())
}

/// "Install and restart": downloads the update found by the last check,
/// checks its signature, starts the installer and closes the app (the exit
/// hook stops the engine first). Refused while anything is being written or
/// downloaded, both before the download and again just before closing.
#[tauri::command]
#[specta::specta]
pub async fn install_update(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let m = state
        .update
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| AppError::Invalid(updater::MSG_NO_UPDATE.into()))?;
    updater::ensure_idle(&state.active_streams, model_downloading(&state))?;
    if state.update_installing.swap(true, Ordering::SeqCst) {
        return Err(AppError::Invalid(updater::MSG_INSTALLING.into()));
    }
    let _flag = InstallingFlag(&state);
    let door = state.door()?;
    let dir = state.data_dir()?.join(updater::UPDATES_DIR);
    let installer = updater::download(
        &door,
        &m,
        &dir,
        updater::key::UPDATE_PUBKEY,
        |downloaded, total| {
            let _ = app.emit(
                <UpdateProgress as tauri_specta::Event>::NAME,
                UpdateProgress { downloaded, total },
            );
        },
    )
    .await?;
    // From here no reply, comparison or delete can start; one that started
    // during the download is caught by the check after it.
    state.active_streams.set_closing(true);
    updater::ensure_idle(&state.active_streams, model_downloading(&state))?;
    // Stop the engine before the installer replaces its files.
    let handle = app.clone();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        crate::shutdown_engine(&handle.state::<AppState>());
    })
    .await;
    if let Err(e) = updater::start_installer(&installer) {
        // Nothing was installed: bring the engine back for the next reply.
        commands::first_run::start_engine(app.clone(), None);
        return Err(e);
    }
    crate::log_info!("starting the installer for {}", m.version);
    app.exit(0);
    Ok(())
}

/// At launch: removes installers left by the last update, then, if checks
/// are on and the last one is over a day old, checks once after a short
/// wait. Failures only go to the log; nothing is shown.
pub fn start_launch_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        if let Ok(dir) = state.data_dir() {
            updater::clear_downloads(dir).await;
        }
        tokio::time::sleep(LAUNCH_DELAY).await;
        let Ok(store) = state.store() else {
            return; // Still locked (passphrase) or never opened: next launch.
        };
        match updater::should_check_on_launch(&store, updater::now_secs()) {
            Ok(true) => {
                if let Err(e) = run_check(&state).await {
                    crate::log_error!("automatic update check failed: {e}");
                }
            }
            Ok(false) => {}
            Err(e) => crate::log_error!("could not read the update setting: {e}"),
        }
    });
}
