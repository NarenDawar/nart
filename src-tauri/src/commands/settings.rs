//! The Settings page's values: appearance, update checks, and the advanced
//! context size. Each is one row in the settings table.
//!
//! Settings keys: `theme`, `text_size`, `reading_width`, `show_advanced`,
//! `tools_enabled`, `web_search_searxng` (the person's own SearXNG server),
//! `context_override` (a token count), `summon_shortcut` (the summon shortcut,
//! owned by `crate::summon`), and `update_checks` (owned by `first_run`, shared
//! here). A stored value that can no longer be read is treated as unset, so a
//! damaged row never locks the page.

use crate::AppState;
use crate::commands::first_run::{set_update_checks_enabled, update_checks_enabled};
use crate::engine::context::{MAX_CONTEXT_OVERRIDE, MIN_CONTEXT_OVERRIDE};
use crate::error::{AppError, Result};
use crate::store::conversations::ConversationId;
use crate::store::{Store, settings};
use crate::summon::{self, SummonStatus};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

pub const THEME: &str = "theme";
pub const TEXT_SIZE: &str = "text_size";
pub const READING_WIDTH: &str = "reading_width";
pub const SHOW_ADVANCED: &str = "show_advanced";
pub const TOOLS_ENABLED: &str = "tools_enabled";
pub const WEB_SEARCH_SEARXNG: &str = "web_search_searxng";
pub const CONTEXT_OVERRIDE: &str = "context_override";
/// Microphone name for dictation; empty means the system default.
pub const VOICE_INPUT_DEVICE: &str = "voice_input_device";
/// Reading voice name for read aloud; empty means automatic.
pub const VOICE_READ_VOICE: &str = "voice_read_voice";
/// Reading speed for read aloud (0.5 to 2.0, default 1.0).
pub const VOICE_READ_RATE: &str = "voice_read_rate";
/// Not a user setting: a launch found no usable graphics chip, so later
/// launches use the processor's small prompt batches. Set once, never shown.
pub const ENGINE_CPU_ONLY: &str = "engine_cpu_only";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    Light,
    Dark,
    /// Follow the operating system.
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TextSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ReadingWidth {
    Narrow,
    #[default]
    Medium,
    Wide,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub theme: ThemeChoice,
    pub text_size: TextSize,
    pub reading_width: ReadingWidth,
    pub update_checks: bool,
    pub show_advanced: bool,
    pub tools_enabled: bool,
    /// The context size asked for in Settings, or null for automatic.
    pub context_override: Option<u32>,
    /// The person's own SearXNG server, or null for DuckDuckGo.
    pub searxng_url: Option<String>,
    /// The dictation microphone name, or empty for the system default.
    pub voice_input_device: String,
    /// The read-aloud voice name, or empty for automatic.
    pub voice_read_voice: String,
    /// The read-aloud speed (0.5 to 2.0).
    pub voice_read_rate: f32,
}

/// What to change. A null field is left as it is.
/// `context_override`: 0 goes back to automatic; otherwise the size in tokens.
/// `searxng_url`: an empty address goes back to DuckDuckGo.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPatch {
    pub theme: Option<ThemeChoice>,
    pub text_size: Option<TextSize>,
    pub reading_width: Option<ReadingWidth>,
    pub update_checks: Option<bool>,
    pub show_advanced: Option<bool>,
    pub tools_enabled: Option<bool>,
    pub context_override: Option<u32>,
    pub searxng_url: Option<String>,
    pub voice_input_device: Option<String>,
    pub voice_read_voice: Option<String>,
    pub voice_read_rate: Option<f32>,
}

pub fn msg_bad_context() -> String {
    format!(
        "Context size must be between {MIN_CONTEXT_OVERRIDE} and {MAX_CONTEXT_OVERRIDE} tokens. Enter a number in that range, or choose automatic."
    )
}

pub fn msg_bad_searxng() -> String {
    "Enter your SearXNG server's address, for example http://localhost:8888.".into()
}

/// The saved SearXNG base address, if the person set one.
pub fn searxng_url(store: &Store) -> Option<url::Url> {
    let raw = settings::get::<String>(store, WEB_SEARCH_SEARXNG)
        .ok()
        .flatten()?;
    parse_searxng(&raw).ok().flatten()
}

/// `Ok(None)` for empty input; else the cleaned address or `Err(msg_bad_searxng())`.
pub fn parse_searxng(input: &str) -> std::result::Result<Option<url::Url>, String> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(None);
    }
    let mut url = url::Url::parse(input).map_err(|_| msg_bad_searxng())?;
    let host_ok = url.host_str().is_some_and(|host| !host.is_empty());
    if !matches!(url.scheme(), "http" | "https")
        || !host_ok
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(msg_bad_searxng());
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(Some(url))
}

/// The saved dictation microphone name, or empty for the system default.
pub fn voice_input_device(store: &Store) -> String {
    settings::get::<String>(store, VOICE_INPUT_DEVICE)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// The saved read-aloud speed, or 1.0.
pub fn voice_read_rate(store: &Store) -> f32 {
    settings::get::<f32>(store, VOICE_READ_RATE)
        .ok()
        .flatten()
        .unwrap_or(1.0)
}

/// Whether the model may use tools. On by default.
pub fn tools_enabled(store: &Store) -> bool {
    settings::get::<bool>(store, TOOLS_ENABLED)
        .ok()
        .flatten()
        .unwrap_or(true)
}

/// The stored size for the engine to use at its next start, if one is set.
pub fn context_override(store: &Store) -> Option<u32> {
    settings::get::<u32>(store, CONTEXT_OVERRIDE)
        .ok()
        .flatten()
        .filter(|n| (MIN_CONTEXT_OVERRIDE..=MAX_CONTEXT_OVERRIDE).contains(n))
}

/// The context size the engine should run with for `page` (`None`: a page
/// not created yet), if one was asked for.
///
/// Ruling: the page's preset's own context size wins; the Settings override
/// is the fallback for a preset that has none; otherwise automatic. The
/// router restarts the engine when the page it serves needs another size.
pub fn context_request(store: &Store, page: Option<ConversationId>) -> Option<u32> {
    let from_preset = crate::store::presets::for_page(store, page)
        .ok()
        .and_then(|p| p.context_size);
    from_preset.or_else(|| context_override(store))
}

/// Whether an earlier launch found no usable graphics chip.
pub fn engine_cpu_only(store: &Store) -> bool {
    settings::get::<bool>(store, ENGINE_CPU_ONLY)
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// Records that the server found no usable graphics chip.
pub fn remember_engine_cpu_only(store: &Store) -> Result<()> {
    settings::set(store, ENGINE_CPU_ONLY, &true)
}

/// A GPU launch put layers on the graphics chip after all (a new driver, a
/// card added): later launches get the normal batches again.
pub fn forget_engine_cpu_only(store: &Store) -> Result<()> {
    settings::set(store, ENGINE_CPU_ONLY, &false)
}

/// Settings key: the CUDA build failed to start on this PC.
pub const ENGINE_CUDA_FAILED: &str = "engine_cuda_failed";

/// Whether the CUDA build failed to start here (then it is not tried again).
pub fn engine_cuda_failed(store: &Store) -> bool {
    settings::get::<bool>(store, ENGINE_CUDA_FAILED)
        .ok()
        .flatten()
        .unwrap_or(false)
}

pub fn remember_engine_cuda_failed(store: &Store) -> Result<()> {
    settings::set(store, ENGINE_CUDA_FAILED, &true)
}

pub fn clear_engine_cuda_failed(store: &Store) -> Result<()> {
    settings::set(store, ENGINE_CUDA_FAILED, &false)
}

fn read<T: serde::de::DeserializeOwned + Default>(store: &Store, key: &str) -> T {
    settings::get::<T>(store, key)
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub fn get_view(store: &Store) -> Result<SettingsView> {
    Ok(SettingsView {
        theme: read(store, THEME),
        text_size: read(store, TEXT_SIZE),
        reading_width: read(store, READING_WIDTH),
        update_checks: update_checks_enabled(store).unwrap_or(false),
        show_advanced: read(store, SHOW_ADVANCED),
        tools_enabled: tools_enabled(store),
        context_override: context_override(store),
        searxng_url: searxng_url(store).map(|u| u.to_string()),
        voice_input_device: voice_input_device(store),
        voice_read_voice: read(store, VOICE_READ_VOICE),
        voice_read_rate: voice_read_rate(store),
    })
}

/// Saves the fields that are set. Nothing is saved if any value is refused.
pub fn apply_patch(store: &Store, patch: &SettingsPatch) -> Result<SettingsView> {
    if let Some(n) = patch.context_override
        && n != 0
        && !(MIN_CONTEXT_OVERRIDE..=MAX_CONTEXT_OVERRIDE).contains(&n)
    {
        return Err(AppError::Invalid(msg_bad_context()));
    }
    let searxng = match &patch.searxng_url {
        Some(input) => Some(parse_searxng(input).map_err(AppError::Invalid)?),
        None => None,
    };
    if let Some(v) = patch.theme {
        settings::set(store, THEME, &v)?;
    }
    if let Some(v) = patch.text_size {
        settings::set(store, TEXT_SIZE, &v)?;
    }
    if let Some(v) = patch.reading_width {
        settings::set(store, READING_WIDTH, &v)?;
    }
    if let Some(v) = patch.update_checks {
        set_update_checks_enabled(store, v)?;
    }
    if let Some(v) = patch.show_advanced {
        settings::set(store, SHOW_ADVANCED, &v)?;
    }
    if let Some(v) = patch.tools_enabled {
        settings::set(store, TOOLS_ENABLED, &v)?;
    }
    if let Some(v) = &patch.voice_input_device {
        settings::set(store, VOICE_INPUT_DEVICE, v)?;
    }
    if let Some(v) = &patch.voice_read_voice {
        settings::set(store, VOICE_READ_VOICE, v)?;
    }
    if let Some(v) = patch.voice_read_rate {
        settings::set(store, VOICE_READ_RATE, &v.clamp(0.5, 2.0))?;
    }
    match patch.context_override {
        Some(0) => {
            store
                .conn()
                .execute("DELETE FROM settings WHERE key = ?1", [CONTEXT_OVERRIDE])?;
        }
        Some(n) => settings::set(store, CONTEXT_OVERRIDE, &n)?,
        None => {}
    }
    match searxng {
        Some(Some(url)) => settings::set(store, WEB_SEARCH_SEARXNG, &url.to_string())?,
        Some(None) => {
            store
                .conn()
                .execute("DELETE FROM settings WHERE key = ?1", [WEB_SEARCH_SEARXNG])?;
        }
        None => {}
    }
    get_view(store)
}

/// Everything the Settings page shows.
#[tauri::command]
#[specta::specta]
pub fn get_settings(state: State<'_, AppState>) -> Result<SettingsView> {
    get_view(&*state.store()?)
}

/// Saves the changed settings and returns all of them as saved.
#[tauri::command]
#[specta::specta]
pub fn update_settings(state: State<'_, AppState>, patch: SettingsPatch) -> Result<SettingsView> {
    apply_patch(&*state.store()?, &patch)
}

/// The saved summon shortcut and whether Windows currently accepts it.
#[tauri::command]
#[specta::specta]
pub fn summon_status(app: AppHandle, state: State<'_, AppState>) -> Result<SummonStatus> {
    Ok(summon::status(&app, &*state.store()?))
}

/// Changes the summon shortcut ("" turns it off) and returns its new status.
#[tauri::command]
#[specta::specta]
pub fn set_summon_shortcut(
    app: AppHandle,
    state: State<'_, AppState>,
    shortcut: String,
) -> Result<SummonStatus> {
    summon::set(&app, &*state.store()?, &shortcut)
}

/// A plain Markdown report of this PC and how the engine is set up, for a beta
/// tester to paste into a GitHub hardware report.
#[tauri::command]
#[specta::specta]
pub async fn beta_hardware_report(state: State<'_, AppState>) -> Result<String> {
    let store = state.store()?;
    let dir = state.models_dir()?;
    let hw = tauri::async_runtime::spawn_blocking(move || crate::hardware::detect(&dir))
        .await
        .map_err(|e| AppError::Io(e.to_string()))?;
    let cpu_only = engine_cpu_only(&store);
    let calibration = settings::get::<crate::engine::calibrate::Calibration>(
        &store,
        crate::commands::first_run::CALIBRATION,
    )?;
    let last = crate::store::models::list_installed(&store)?
        .into_iter()
        .filter(|m| m.last_used.is_some())
        .max_by_key(|m| m.last_used);
    let (last_size, last_quant) = match &last {
        Some(m) => (
            Some(u64::try_from(m.size_bytes).unwrap_or(0)),
            m.quant.clone(),
        ),
        None => (None, None),
    };
    let input = crate::hardware::report::ReportInput {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        os: sysinfo::System::long_os_version().unwrap_or_else(|| "unknown".into()),
        hw,
        engine_build: crate::hardware::report::engine_build(),
        engine_kind: if state
            .engine_on_cuda
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            "CUDA"
        } else if cpu_only {
            "CPU"
        } else {
            "Vulkan"
        },
        cpu_only_remembered: cpu_only,
        calibration_tokens_per_sec: calibration.map(|c| c.tokens_per_sec),
        last_model_size_bytes: last_size,
        last_model_quant: last_quant,
        context_tokens: context_override(&store),
    };
    Ok(crate::hardware::report::render(&input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    #[test]
    fn a_new_notebook_has_the_plain_defaults() {
        let (_d, _k, s) = fresh();
        let v = get_view(&s).unwrap();
        assert_eq!(
            v,
            SettingsView {
                theme: ThemeChoice::System,
                text_size: TextSize::Medium,
                reading_width: ReadingWidth::Medium,
                update_checks: false,
                show_advanced: false,
                tools_enabled: true,
                context_override: None,
                searxng_url: None,
                voice_input_device: String::new(),
                voice_read_voice: String::new(),
                voice_read_rate: 1.0,
            }
        );
    }

    #[test]
    fn a_patch_changes_only_the_fields_it_sets() {
        let (_d, _k, s) = fresh();
        let v = apply_patch(
            &s,
            &SettingsPatch {
                theme: Some(ThemeChoice::Dark),
                show_advanced: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v.theme, ThemeChoice::Dark);
        assert!(v.show_advanced);
        assert_eq!(v.text_size, TextSize::Medium);
        let v = apply_patch(
            &s,
            &SettingsPatch {
                text_size: Some(TextSize::Large),
                reading_width: Some(ReadingWidth::Narrow),
                update_checks: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        // Earlier values are kept, and update checks share first run's key.
        assert_eq!(v.theme, ThemeChoice::Dark);
        assert_eq!(v.text_size, TextSize::Large);
        assert_eq!(v.reading_width, ReadingWidth::Narrow);
        assert!(v.update_checks);
        assert!(update_checks_enabled(&s).unwrap());
        // And it all comes back from a fresh read.
        assert_eq!(get_view(&s).unwrap(), v);
    }

    #[test]
    fn context_override_is_validated_stored_and_cleared() {
        let (_d, _k, s) = fresh();
        let set = |n| {
            apply_patch(
                &s,
                &SettingsPatch {
                    context_override: Some(n),
                    ..Default::default()
                },
            )
        };
        assert_eq!(set(16384).unwrap().context_override, Some(16384));
        assert_eq!(context_override(&s), Some(16384));
        for bad in [1, 2047, MAX_CONTEXT_OVERRIDE + 1] {
            let e = set(bad).unwrap_err();
            assert!(matches!(e, AppError::Invalid(m) if m == msg_bad_context()));
        }
        // A refused value changes nothing.
        assert_eq!(context_override(&s), Some(16384));
        assert_eq!(set(0).unwrap().context_override, None);
        assert_eq!(context_override(&s), None);
    }

    #[test]
    fn tools_are_on_by_default_and_a_patch_turns_them_off() {
        let (_d, _k, s) = fresh();
        assert!(tools_enabled(&s));
        assert!(get_view(&s).unwrap().tools_enabled);
        let v = apply_patch(
            &s,
            &SettingsPatch {
                tools_enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!v.tools_enabled);
        assert!(!tools_enabled(&s));
        assert!(!get_view(&s).unwrap().tools_enabled);
    }

    #[test]
    fn nothing_is_saved_when_a_value_is_refused() {
        let (_d, _k, s) = fresh();
        let r = apply_patch(
            &s,
            &SettingsPatch {
                theme: Some(ThemeChoice::Dark),
                context_override: Some(5),
                ..Default::default()
            },
        );
        assert!(r.is_err());
        assert_eq!(get_view(&s).unwrap().theme, ThemeChoice::System);
    }

    #[test]
    fn a_damaged_row_reads_as_unset() {
        let (_d, _k, s) = fresh();
        settings::set(&s, THEME, &"purple").unwrap();
        settings::set(&s, CONTEXT_OVERRIDE, &12u32).unwrap();
        let v = get_view(&s).unwrap();
        assert_eq!(v.theme, ThemeChoice::System);
        assert_eq!(v.context_override, None);
    }

    #[test]
    fn searxng_address_is_cleaned_and_saved() {
        let (_d, _k, s) = fresh();
        let v = apply_patch(
            &s,
            &SettingsPatch {
                searxng_url: Some("http://localhost:8888".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v.searxng_url.as_deref(), Some("http://localhost:8888/"));
        assert_eq!(
            searxng_url(&s).map(|u| u.to_string()),
            Some("http://localhost:8888/".into())
        );
        let v = apply_patch(
            &s,
            &SettingsPatch {
                searxng_url: Some("https://s.example/searx".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v.searxng_url.as_deref(), Some("https://s.example/searx/"));
    }

    #[test]
    fn bad_searxng_addresses_are_refused_and_nothing_saves() {
        let (_d, _k, s) = fresh();
        for bad in ["ftp://x", "localhost:8888", "http://x/?a=1", "http://x/#f"] {
            let r = apply_patch(
                &s,
                &SettingsPatch {
                    searxng_url: Some(bad.into()),
                    tools_enabled: Some(false),
                    ..Default::default()
                },
            );
            let e = r.unwrap_err();
            let refused = matches!(&e, AppError::Invalid(m) if m == &msg_bad_searxng());
            assert!(refused, "{bad}: {e:?}");
            assert!(tools_enabled(&s), "{bad}");
            assert_eq!(get_view(&s).unwrap().searxng_url, None, "{bad}");
        }
    }

    #[test]
    fn empty_searxng_clears_it() {
        let (_d, _k, s) = fresh();
        apply_patch(
            &s,
            &SettingsPatch {
                searxng_url: Some("http://localhost:8888".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(searxng_url(&s).is_some());
        let v = apply_patch(
            &s,
            &SettingsPatch {
                searxng_url: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v.searxng_url, None);
        assert!(searxng_url(&s).is_none());
        assert_eq!(get_view(&s).unwrap().searxng_url, None);
    }

    #[test]
    fn voice_settings_round_trip_and_rate_is_clamped() {
        let (_d, _k, s) = fresh();
        let v = apply_patch(
            &s,
            &SettingsPatch {
                voice_input_device: Some("Microphone Array".into()),
                voice_read_voice: Some("Microsoft Zira".into()),
                voice_read_rate: Some(1.5),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(v.voice_input_device, "Microphone Array");
        assert_eq!(v.voice_read_voice, "Microsoft Zira");
        assert_eq!(v.voice_read_rate, 1.5);
        assert_eq!(voice_input_device(&s), "Microphone Array");
        assert_eq!(get_view(&s).unwrap(), v);

        let high = apply_patch(
            &s,
            &SettingsPatch {
                voice_read_rate: Some(3.0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(high.voice_read_rate, 2.0);
        assert_eq!(voice_read_rate(&s), 2.0);
        let low = apply_patch(
            &s,
            &SettingsPatch {
                voice_read_rate: Some(0.1),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(low.voice_read_rate, 0.5);
        assert_eq!(voice_read_rate(&s), 0.5);
    }

    #[test]
    fn the_patch_reads_the_names_the_interface_sends() {
        let p: SettingsPatch = serde_json::from_str(
            r#"{"theme":"dark","textSize":null,"readingWidth":"wide","updateChecks":null,"showAdvanced":true,"toolsEnabled":false,"contextOverride":4096}"#,
        )
        .unwrap();
        assert_eq!(p.theme, Some(ThemeChoice::Dark));
        assert_eq!(p.reading_width, Some(ReadingWidth::Wide));
        assert_eq!(p.show_advanced, Some(true));
        assert_eq!(p.tools_enabled, Some(false));
        assert_eq!(p.context_override, Some(4096));
        assert_eq!(p.text_size, None);
    }
}
