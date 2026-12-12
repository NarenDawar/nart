//! Passphrase mode: unlock at launch, set a passphrase, remove it.
//!
//! The work is in `store::passphrase`. Here: the wait after a wrong try, the
//! slow key derivation moved off the interface thread, and what the app
//! starts once the notebook opens.

use crate::error::{AppError, Result};
use crate::store::passphrase::{self, MSG_NOT_LOCKED, MSG_WRONG, Unlocked};
use crate::{AppState, OpenState};
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, State};
use zeroize::Zeroizing;

/// How the notebook's key is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KeyMode {
    /// True when a passphrase is asked for at every launch.
    pub passphrase: bool,
}

/// The wait before the answer to wrong try number `failures`: half a second
/// longer each time, up to five seconds.
pub fn backoff(failures: u32) -> Duration {
    Duration::from_millis(u64::from(failures.min(10)) * 500)
}

#[tauri::command]
#[specta::specta]
pub fn key_mode(state: State<'_, AppState>) -> Result<KeyMode> {
    Ok(KeyMode {
        passphrase: passphrase::is_enabled(state.data_dir()?)?,
    })
}

/// Opens a locked notebook. A wrong passphrase is answered after a wait that
/// grows with each try.
#[tauri::command]
#[specta::specta]
pub async fn unlock(app: AppHandle, state: State<'_, AppState>, passphrase: String) -> Result<()> {
    if state.open_state() != OpenState::Locked {
        return Err(AppError::Invalid(MSG_NOT_LOCKED.into()));
    }
    let dir = state.data_dir()?.to_path_buf();
    let keys = state.keys()?;
    let typed = Zeroizing::new(passphrase);
    let outcome = tokio::task::spawn_blocking(move || passphrase::unlock(&dir, &*keys, &typed))
        .await
        .map_err(|e| AppError::Failed(format!("unlock task: {e}")))??;
    match outcome {
        Unlocked::WrongPassphrase => {
            let failures = state.unlock_failures.fetch_add(1, Ordering::SeqCst) + 1;
            tokio::time::sleep(backoff(failures)).await;
            Err(AppError::Invalid(MSG_WRONG.into()))
        }
        Unlocked::Opened(store) => {
            state.unlock_failures.store(0, Ordering::SeqCst);
            state.set_store(Arc::new(store))?;
            crate::commands::privacy::ensure_net_forwarder(&app, &state);
            crate::summon::apply_saved(&app);
            // Only now does the engine start: nothing ran while locked.
            if crate::commands::first_run::status(&state).kind
                == crate::commands::first_run::AppStatusKind::Ready
            {
                crate::commands::first_run::start_engine(app, None);
            }
            Ok(())
        }
    }
}

/// Plain sentences pass through; anything else is logged and shown as the
/// one message that says what to do.
fn plain(e: AppError) -> AppError {
    if matches!(e, AppError::Invalid(_)) {
        return e;
    }
    crate::log_error!("changing the notebook lock failed: {e:?}");
    AppError::Failed(passphrase::MSG_SWITCH_FAILED.into())
}

/// Locks the notebook with a passphrase. There is no way back if it is lost.
#[tauri::command]
#[specta::specta]
pub async fn set_passphrase(
    state: State<'_, AppState>,
    passphrase: String,
    confirm: String,
) -> Result<()> {
    let store = state.store()?;
    let dir = state.data_dir()?.to_path_buf();
    let keys = state.keys()?;
    let (pass, again) = (Zeroizing::new(passphrase), Zeroizing::new(confirm));
    tokio::task::spawn_blocking(move || {
        store.set_passphrase_with(&dir, &*keys, &pass, &again, |_| Ok(()))
    })
    .await
    .map_err(|e| AppError::Failed(format!("passphrase task: {e}")))?
    .map_err(plain)
}

/// Goes back to a key kept by Windows, after checking the current passphrase.
#[tauri::command]
#[specta::specta]
pub async fn remove_passphrase(state: State<'_, AppState>, current: String) -> Result<()> {
    let store = state.store()?;
    let dir = state.data_dir()?.to_path_buf();
    let keys = state.keys()?;
    let current = Zeroizing::new(current);
    tokio::task::spawn_blocking(move || {
        store.remove_passphrase_with(&dir, &*keys, &current, |_| Ok(()))
    })
    .await
    .map_err(|e| AppError::Failed(format!("passphrase task: {e}")))?
    .map_err(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::first_run::{AppStatusKind, status};

    #[test]
    fn a_locked_app_opens_nothing_and_says_locked() {
        let (dir, keys, store) = crate::store::testutil::fresh();
        store
            .set_passphrase_with(
                dir.path(),
                &keys,
                "correct horse battery",
                "correct horse battery",
                |_| Ok(()),
            )
            .unwrap();
        drop(store);
        let keys: crate::SharedKeys = Arc::new(keys);
        let app = AppState::default();
        app.set_location(dir.path().to_path_buf(), keys);
        app.try_open();
        assert_eq!(app.open_state(), OpenState::Locked);
        assert_eq!(status(&app).kind, AppStatusKind::Locked);
        // No store, so no network door: nothing can be logged or sent, and no
        // engine was started.
        assert!(app.store().is_err() && app.door().is_err());
        assert!(app.router.current().is_none());
    }

    #[test]
    fn wrong_passphrase_backs_off() {
        assert_eq!(backoff(1), Duration::from_millis(500));
        assert_eq!(backoff(2), Duration::from_secs(1));
        assert_eq!(backoff(9), Duration::from_millis(4500));
        // Capped at five seconds however many tries.
        assert_eq!(backoff(10), Duration::from_secs(5));
        assert_eq!(backoff(1000), Duration::from_secs(5));
    }
}
