//! The system-wide shortcut that brings Nart to the front ("summon").
//! Stored in the settings table as `summon_shortcut`: "" means off, a
//! missing row means DEFAULT_SHORTCUT.

use crate::error::{AppError, Result};
use crate::store::{Store, settings};
use serde::Serialize;
use std::str::FromStr;
use tauri::Manager;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut};
use tauri_specta::Event;

pub const SUMMON_SHORTCUT: &str = "summon_shortcut";
pub const DEFAULT_SHORTCUT: &str = "Alt+Shift+Space";
pub const MSG_NEEDS_MODIFIER: &str = "A shortcut needs Ctrl or Alt, plus one other key.";

pub fn msg_taken(s: &str) -> String {
    format!("Another app is already using {s}. Choose a different shortcut.")
}

/// The tauri-specta event `summon://shown`, sent after the shortcut brought the window forward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct SummonShown;

impl tauri_specta::Event for SummonShown {
    const NAME: &'static str = "summon://shown";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SummonStatus {
    /// The saved shortcut, e.g. "Alt+Shift+Space"; "" when turned off.
    pub shortcut: String,
    /// Windows accepted it (false when off, or when another app holds it).
    pub active: bool,
}

/// Parses and checks a shortcut string. Ok(Shortcut) only when it parses with
/// `Shortcut::from_str` (tauri_plugin_global_shortcut::Shortcut) AND has the
/// CONTROL or ALT modifier. Otherwise Err(AppError::Invalid(MSG_NEEDS_MODIFIER.into())).
pub fn parse(s: &str) -> Result<Shortcut> {
    let shortcut = Shortcut::from_str(s)
        .map_err(|_| AppError::Invalid(MSG_NEEDS_MODIFIER.into()))?;
    if !shortcut.mods.contains(Modifiers::CONTROL) && !shortcut.mods.contains(Modifiers::ALT) {
        return Err(AppError::Invalid(MSG_NEEDS_MODIFIER.into()));
    }
    Ok(shortcut)
}

/// The saved shortcut: the stored string, or DEFAULT_SHORTCUT when no row or the row can't be read.
pub fn saved(store: &Store) -> String {
    settings::get::<String>(store, SUMMON_SHORTCUT)
        .ok()
        .flatten()
        .unwrap_or_else(|| DEFAULT_SHORTCUT.to_string())
}

/// Registers the saved shortcut (unregister_all first). Errors are logged with
/// crate::log_error! and swallowed. Called from setup after the store opens and after unlock.
pub fn apply_saved(app: &tauri::AppHandle) {
    let Ok(store) = app.state::<crate::AppState>().store() else {
        return;
    };
    let wanted = saved(&store);
    let shortcuts = app.global_shortcut();
    if let Err(e) = shortcuts.unregister_all() {
        crate::log_error!("summon: could not clear the old shortcut: {e:?}");
    }
    if wanted.is_empty() {
        return;
    }
    match parse(&wanted) {
        Ok(shortcut) => {
            if let Err(e) = shortcuts.register(shortcut) {
                crate::log_error!("summon: could not register {wanted}: {e:?}");
            }
        }
        Err(e) => crate::log_error!("summon: the saved shortcut {wanted} is not valid: {e:?}"),
    }
}

/// Status for Settings: shortcut = saved(store), active = !shortcut.is_empty()
/// && parse ok && app.global_shortcut().is_registered(that shortcut).
pub fn status(app: &tauri::AppHandle, store: &Store) -> SummonStatus {
    let shortcut = saved(store);
    let active = !shortcut.is_empty()
        && parse(&shortcut)
            .map(|s| app.global_shortcut().is_registered(s))
            .unwrap_or(false);
    SummonStatus { shortcut, active }
}

/// Change it. "" = off: unregister_all, save "", return status.
/// Otherwise: parse (refuse as above), unregister_all, register the new one;
/// if register fails: re-register the old saved one (ignore its error) and return
/// Err(AppError::Invalid(msg_taken(s))) WITHOUT saving. On success save s and return status.
pub fn set(app: &tauri::AppHandle, store: &Store, s: &str) -> Result<SummonStatus> {
    let shortcuts = app.global_shortcut();
    if s.is_empty() {
        if let Err(e) = shortcuts.unregister_all() {
            crate::log_error!("summon: could not turn the shortcut off: {e:?}");
        }
        settings::set(store, SUMMON_SHORTCUT, &String::new())?;
        return Ok(status(app, store));
    }
    let shortcut = parse(s)?;
    let old = saved(store);
    if let Err(e) = shortcuts.unregister_all() {
        crate::log_error!("summon: could not clear the old shortcut: {e:?}");
    }
    if let Err(e) = shortcuts.register(shortcut) {
        crate::log_error!("summon: could not register {s}: {e:?}");
        if let Ok(previous) = parse(&old) {
            let _ = shortcuts.register(previous);
        }
        return Err(AppError::Invalid(msg_taken(s)));
    }
    settings::set(store, SUMMON_SHORTCUT, &s.to_string())?;
    Ok(status(app, store))
}

/// Pressed handler: window "main". If it is visible, not minimized and focused: minimize it.
/// Else: unminimize, show, set_focus, then emit SummonShown. Every window error is logged and ignored.
pub fn on_pressed(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        crate::log_error!("summon: the main window could not be found");
        return;
    };
    let visible = match window.is_visible() {
        Ok(v) => v,
        Err(e) => {
            crate::log_error!("summon: could not read the window's visibility: {e:?}");
            false
        }
    };
    let minimized = match window.is_minimized() {
        Ok(v) => v,
        Err(e) => {
            crate::log_error!("summon: could not read whether the window is minimized: {e:?}");
            false
        }
    };
    let focused = match window.is_focused() {
        Ok(v) => v,
        Err(e) => {
            crate::log_error!("summon: could not read whether the window is focused: {e:?}");
            false
        }
    };
    if visible && !minimized && focused {
        if let Err(e) = window.minimize() {
            crate::log_error!("summon: could not minimize the window: {e:?}");
        }
        return;
    }
    if let Err(e) = window.unminimize() {
        crate::log_error!("summon: could not unminimize the window: {e:?}");
    }
    if let Err(e) = window.show() {
        crate::log_error!("summon: could not show the window: {e:?}");
    }
    if let Err(e) = window.set_focus() {
        crate::log_error!("summon: could not focus the window: {e:?}");
    }
    if let Err(e) = SummonShown.emit(app) {
        crate::log_error!("summon: could not send the shown event: {e:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::settings;

    #[test]
    fn parse_accepts_shortcuts_with_ctrl_or_alt() {
        for good in ["Alt+Shift+Space", "Ctrl+Alt+K", "Control+Shift+N"] {
            assert!(parse(good).is_ok(), "{good} should be accepted");
        }
        assert!(parse(DEFAULT_SHORTCUT).is_ok());
    }

    #[test]
    fn parse_refuses_a_shortcut_without_ctrl_or_alt() {
        for bad in ["Shift+A", "A", "Space", "", "Ctrl+"] {
            let e = parse(bad).unwrap_err();
            assert!(
                matches!(e, AppError::Invalid(m) if m == MSG_NEEDS_MODIFIER),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn saved_falls_back_to_the_default_and_follows_the_row() {
        let (_d, _k, s) = crate::store::testutil::fresh();
        assert_eq!(saved(&s), DEFAULT_SHORTCUT);
        settings::set(&s, SUMMON_SHORTCUT, &"".to_string()).unwrap();
        assert_eq!(saved(&s), "");
        settings::set(&s, SUMMON_SHORTCUT, &"Ctrl+Alt+K".to_string()).unwrap();
        assert_eq!(saved(&s), "Ctrl+Alt+K");
    }
}
