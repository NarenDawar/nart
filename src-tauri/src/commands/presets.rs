//! Preset commands: list, save, duplicate, delete, export, import, and
//! choosing a preset for a page.
//!
//! The rules live in `store::presets`. This file adds what a command needs:
//! the preset file format, the checks on file paths (the save dialog gives
//! them, Rust writes the file), and the note a page gets when its preset
//! changes.

use crate::AppState;
use crate::chat::attachments::is_remote_or_device_path;
use crate::chat::export::{MSG_BAD_DEST, check_dest, has_extension};
use crate::chat::service::ActiveStreams;
use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::conversations::{
    ConversationId, SwitchMarker, get_engine_choice, insert_switch_marker, set_engine_choice,
};
use crate::store::presets::{self, Preset, PresetId, PresetInput};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::State;

/// Value of `"format"` in a preset file.
pub const FILE_FORMAT: &str = "nart-preset";
pub const FILE_VERSION: u32 = 1;
/// A preset file is a few KB. Anything bigger is not one, and is never read.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

pub const MSG_NOT_JSON: &str =
    "Presets are saved as .json files. Choose a name that ends in .json.";
pub const MSG_IMPORT_REMOTE: &str = "Presets can only be opened from a folder on this computer. Copy the file here, then import the copy.";
pub const MSG_BAD_FILE: &str =
    "That file is not a preset from this app. Choose a preset file that ends in .json.";
pub const MSG_FILE_TOO_BIG: &str = "That file is too big to be a preset. Choose another file.";
pub const MSG_READ_FAILED: &str =
    "That file could not be read. Check that it is still there, then try again.";
pub const MSG_WRITE_FAILED: &str =
    "The preset could not be saved there. Choose another place and try again.";

/// The text of a preset file. Only the preset's settings: no id, and nothing
/// about this computer or the pages that use it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresetFile {
    format: String,
    version: u32,
    name: String,
    #[serde(default)]
    system_prompt: String,
    temperature: Option<f32>,
    top_p: Option<f32>,
    top_k: Option<u32>,
    min_p: Option<f32>,
    repeat_penalty: Option<f32>,
    max_tokens: Option<u32>,
    context_size: Option<u32>,
}

pub fn file_text(p: &Preset) -> Result<String> {
    let f = PresetFile {
        format: FILE_FORMAT.into(),
        version: FILE_VERSION,
        name: p.name.clone(),
        system_prompt: p.system_prompt.clone(),
        temperature: p.temperature,
        top_p: p.top_p,
        top_k: p.top_k,
        min_p: p.min_p,
        repeat_penalty: p.repeat_penalty,
        max_tokens: p.max_tokens,
        context_size: p.context_size,
    };
    Ok(serde_json::to_string_pretty(&f)?)
}

/// Writes a preset to `dest`, the exact `.json` file the save dialog gave.
pub fn export(store: &Store, id: PresetId, dest: &Path) -> Result<()> {
    check_dest(dest)?;
    if dest.is_dir() {
        return Err(AppError::Invalid(MSG_BAD_DEST.into()));
    }
    if !has_extension(dest, "json") {
        return Err(AppError::Invalid(MSG_NOT_JSON.into()));
    }
    let text = file_text(&presets::get(store, id)?)?;
    std::fs::write(dest, text).map_err(|e| {
        crate::log_error!("preset export write failed: {e}");
        AppError::Invalid(MSG_WRITE_FAILED.into())
    })
}

fn read_file(path: &Path) -> Result<String> {
    if is_remote_or_device_path(path) {
        return Err(AppError::Invalid(MSG_IMPORT_REMOTE.into()));
    }
    if !has_extension(path, "json") {
        return Err(AppError::Invalid(MSG_BAD_FILE.into()));
    }
    let meta = std::fs::metadata(path).map_err(|e| {
        crate::log_error!("preset import could not open the file: {e}");
        AppError::Invalid(MSG_READ_FAILED.into())
    })?;
    if !meta.is_file() {
        return Err(AppError::Invalid(MSG_BAD_FILE.into()));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(AppError::Invalid(MSG_FILE_TOO_BIG.into()));
    }
    std::fs::read_to_string(path).map_err(|e| {
        crate::log_error!("preset import could not read the file: {e}");
        AppError::Invalid(MSG_READ_FAILED.into())
    })
}

/// Reads a preset file and adds it as a custom preset. Every value is
/// checked first; nothing is saved when one is refused. A name already in
/// use becomes "NAME (2)".
pub fn import(store: &Store, path: &Path) -> Result<Preset> {
    let text = read_file(path)?;
    let f: PresetFile =
        serde_json::from_str(&text).map_err(|_| AppError::Invalid(MSG_BAD_FILE.into()))?;
    if f.format != FILE_FORMAT || f.version != FILE_VERSION {
        return Err(AppError::Invalid(MSG_BAD_FILE.into()));
    }
    presets::add_imported(
        store,
        &PresetInput {
            id: None,
            name: f.name,
            system_prompt: f.system_prompt,
            temperature: f.temperature,
            top_p: f.top_p,
            top_k: f.top_k,
            min_p: f.min_p,
            repeat_penalty: f.repeat_penalty,
            max_tokens: f.max_tokens,
            context_size: f.context_size,
        },
    )
}

/// Gives a page a preset and notes the change in the page, so the reader can
/// see where the answers changed. Refused while a reply is being written
/// there. Choosing the preset the page already uses changes nothing and adds
/// no note. A page with no messages yet gets no note either.
pub fn apply_page_preset(
    store: &Store,
    streams: &std::sync::Arc<ActiveStreams>,
    c: ConversationId,
    preset_id: PresetId,
) -> Result<Preset> {
    let preset = presets::get(store, preset_id)?;
    // Holding the page's slot also keeps a send from starting mid-switch.
    let _slot = streams.reserve(c)?;
    let before = presets::for_page(store, Some(c))?;
    let mut choice = get_engine_choice(store, c)?;
    choice.preset_id = Some(preset.id.0);
    set_engine_choice(store, c, &choice)?;
    if before.id != preset.id {
        insert_switch_marker(
            store,
            c,
            &SwitchMarker {
                switch: "preset".into(),
                to: preset.name.clone(),
                place: choice.model_kind.as_str().into(),
            },
        )?;
    }
    Ok(preset)
}

// ------------------------------------------------------------- commands

#[tauri::command]
#[specta::specta]
pub fn list_presets(state: State<'_, AppState>) -> Result<Vec<Preset>> {
    presets::list(&*state.store()?)
}

/// Creates a preset (no id) or updates a custom one.
#[tauri::command]
#[specta::specta]
pub fn save_preset(state: State<'_, AppState>, p: PresetInput) -> Result<Preset> {
    presets::save(&*state.store()?, &p)
}

#[tauri::command]
#[specta::specta]
pub fn duplicate_preset(state: State<'_, AppState>, id: PresetId) -> Result<Preset> {
    presets::duplicate(&*state.store()?, id)
}

/// Refused for a built-in preset and for one a page still uses.
#[tauri::command]
#[specta::specta]
pub fn delete_preset(state: State<'_, AppState>, id: PresetId) -> Result<()> {
    presets::delete(&*state.store()?, id)
}

/// Saves a preset to the `.json` file picked in the save dialog.
#[tauri::command]
#[specta::specta]
pub async fn export_preset(state: State<'_, AppState>, id: PresetId, dest: String) -> Result<()> {
    let store = state.store()?;
    tauri::async_runtime::spawn_blocking(move || export(&store, id, &PathBuf::from(dest)))
        .await
        .map_err(|e| {
            crate::log_error!("preset export did not finish: {e}");
            AppError::Failed("The export did not finish. Try again.".into())
        })?
}

/// Adds the preset in the `.json` file picked in the open dialog.
#[tauri::command]
#[specta::specta]
pub async fn import_preset(state: State<'_, AppState>, path: String) -> Result<Preset> {
    let store = state.store()?;
    tauri::async_runtime::spawn_blocking(move || import(&store, &PathBuf::from(path)))
        .await
        .map_err(|e| {
            crate::log_error!("preset import did not finish: {e}");
            AppError::Failed("The import did not finish. Try again.".into())
        })?
}

/// Which preset a page uses (Balanced when none was chosen).
#[tauri::command]
#[specta::specta]
pub fn get_page_preset(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
) -> Result<Preset> {
    presets::for_page(&*state.store()?, Some(conversation_id))
}

#[tauri::command]
#[specta::specta]
pub fn set_page_preset(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    preset_id: PresetId,
) -> Result<Preset> {
    apply_page_preset(
        &*state.store()?,
        &state.active_streams,
        conversation_id,
        preset_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::settings::{CONTEXT_OVERRIDE, context_request};
    use crate::store::conversations::create_conversation;
    use crate::store::presets::*;
    use crate::store::{settings, testutil::fresh};

    fn input(name: &str) -> PresetInput {
        PresetInput {
            id: None,
            name: name.into(),
            system_prompt: "Be brief.".into(),
            temperature: Some(0.5),
            top_p: Some(0.9),
            top_k: Some(30),
            min_p: Some(0.05),
            repeat_penalty: Some(1.2),
            max_tokens: Some(256),
            context_size: Some(8192),
        }
    }

    fn count(s: &Store) -> i64 {
        s.conn()
            .query_row("SELECT count(*) FROM presets", [], |r| r.get(0))
            .unwrap()
    }

    fn named(s: &Store, name: &str) -> Preset {
        list(s)
            .unwrap()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap()
    }

    fn file_with(dir: &Path, name: &str, text: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn plain(e: AppError) -> String {
        match e {
            AppError::Invalid(m) => m,
            other => panic!("expected a plain refusal, got {other:?}"),
        }
    }

    #[test]
    fn preset_import_rejects_out_of_range() {
        let (d, _k, s) = fresh();
        let before = count(&s);
        let good = file_text(&save(&s, &input("Seed")).unwrap()).unwrap();
        let before = before + 1;

        // Temperature 5.
        let hot = good
            .replace("\"temperature\": 0.5", "\"temperature\": 5.0")
            .replace("Seed", "Hot");
        assert!(hot.contains("5.0"));
        let msg = plain(import(&s, &file_with(d.path(), "hot.json", &hot)).unwrap_err());
        assert!(
            msg.contains("Temperature") && msg.contains("0 and 2"),
            "{msg}"
        );

        // A 100 KB prompt.
        let big = serde_json::json!({
            "format": FILE_FORMAT, "version": FILE_VERSION, "name": "Big",
            "systemPrompt": "x".repeat(100 * 1024),
        })
        .to_string();
        let msg = plain(import(&s, &file_with(d.path(), "big.json", &big)).unwrap_err());
        assert_eq!(msg, MSG_PROMPT_LENGTH_FOR_TEST);

        // Each other bound, and the name.
        for (field, value) in [
            ("topP", "1.5"),
            ("topK", "201"),
            ("minP", "-0.1"),
            ("repeatPenalty", "0.5"),
            ("maxTokens", "5"),
            ("maxTokens", "100000"),
            ("contextSize", "100"),
            ("contextSize", "999999"),
        ] {
            let t =
                format!(r#"{{"format":"{FILE_FORMAT}","version":1,"name":"B","{field}":{value}}}"#);
            assert!(
                import(&s, &file_with(d.path(), "b.json", &t)).is_err(),
                "{field}={value}"
            );
        }
        let t = format!(r#"{{"format":"{FILE_FORMAT}","version":1,"name":"  "}}"#);
        assert!(import(&s, &file_with(d.path(), "n.json", &t)).is_err());

        // Nothing was saved by any of them.
        assert_eq!(count(&s), before);
    }

    const MSG_PROMPT_LENGTH_FOR_TEST: &str =
        "The system prompt is too long. Keep it under 8,000 characters.";

    #[test]
    fn a_file_that_is_not_a_preset_is_refused_in_plain_words() {
        let (d, _k, s) = fresh();
        for (name, text) in [
            ("a.json", "not json at all"),
            ("b.json", r#"{"name":"X"}"#),
            ("c.json", r#"{"format":"other","version":1,"name":"X"}"#),
            (
                "d.json",
                r#"{"format":"nart-preset","version":9,"name":"X"}"#,
            ),
        ] {
            let msg = plain(import(&s, &file_with(d.path(), name, text)).unwrap_err());
            assert_eq!(msg, MSG_BAD_FILE);
        }
        // Wrong kind of file, missing file, and a folder.
        let txt = file_with(d.path(), "p.txt", "{}");
        assert_eq!(plain(import(&s, &txt).unwrap_err()), MSG_BAD_FILE);
        let missing = d.path().join("gone.json");
        assert_eq!(plain(import(&s, &missing).unwrap_err()), MSG_READ_FAILED);
        let folder = d.path().join("dir.json");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(plain(import(&s, &folder).unwrap_err()), MSG_BAD_FILE);
        // A file far bigger than any preset is not read.
        let huge = file_with(d.path(), "huge.json", &" ".repeat(300 * 1024));
        assert_eq!(plain(import(&s, &huge).unwrap_err()), MSG_FILE_TOO_BIG);
        assert_eq!(count(&s), 3);
    }

    #[test]
    fn builtin_presets_cannot_be_edited_or_deleted() {
        let (_d, _k, s) = fresh();
        let b = named(&s, "Balanced");
        assert!(b.builtin);
        let mut edit = input("Balanced");
        edit.id = Some(b.id);
        assert_eq!(plain(save(&s, &edit).unwrap_err()), MSG_BUILTIN);
        assert_eq!(plain(delete(&s, b.id).unwrap_err()), MSG_BUILTIN);
        assert_eq!(named(&s, "Balanced"), b);
        // A built-in can be copied, and the copy is a normal preset.
        let copy = duplicate(&s, b.id).unwrap();
        assert!(!copy.builtin);
        assert_eq!(copy.name, "Balanced copy");
        assert_eq!(copy.top_k, b.top_k);
        assert_eq!(duplicate(&s, b.id).unwrap().name, "Balanced copy (2)");
        // ...which can be edited and deleted.
        let mut edit = input("Mine");
        edit.id = Some(copy.id);
        let saved = save(&s, &edit).unwrap();
        assert_eq!((saved.id, saved.name.as_str()), (copy.id, "Mine"));
        delete(&s, copy.id).unwrap();
        assert!(matches!(get(&s, copy.id), Err(AppError::NotFound)));
    }

    #[test]
    fn names_are_unique_and_limited() {
        let (_d, _k, s) = fresh();
        save(&s, &input("Mine")).unwrap();
        assert_eq!(plain(save(&s, &input("Mine")).unwrap_err()), MSG_NAME_TAKEN);
        assert_eq!(
            plain(save(&s, &input("Balanced")).unwrap_err()),
            MSG_NAME_TAKEN
        );
        assert_eq!(plain(save(&s, &input("")).unwrap_err()), MSG_NAME_LENGTH);
        assert_eq!(
            plain(save(&s, &input(&"n".repeat(61))).unwrap_err()),
            MSG_NAME_LENGTH
        );
        assert!(save(&s, &input(&"n".repeat(60))).is_ok());
        // Ranges are inclusive at both ends.
        let mut edge = input("Edge");
        edge.temperature = Some(2.0);
        edge.top_p = Some(0.0);
        edge.top_k = Some(200);
        edge.min_p = Some(1.0);
        edge.repeat_penalty = Some(1.0);
        edge.max_tokens = Some(16);
        edge.context_size = Some(512);
        assert!(save(&s, &edge).is_ok());
        let mut edge = input("Edge2");
        edge.max_tokens = Some(MAX_MAX_TOKENS);
        edge.context_size = Some(131072);
        edge.system_prompt = "x".repeat(8000);
        assert!(save(&s, &edge).is_ok());
        edge.name = "Edge3".into();
        edge.max_tokens = Some(MAX_MAX_TOKENS + 1);
        assert!(save(&s, &edge).is_err());
        edge.max_tokens = None;
        edge.system_prompt = "x".repeat(8001);
        assert!(save(&s, &edge).is_err());
        // NaN is never in range.
        let mut nan = input("Nan");
        nan.temperature = Some(f32::NAN);
        assert!(save(&s, &nan).is_err());
    }

    #[test]
    fn export_import_round_trip() {
        let (d, _k, s) = fresh();
        let made = save(&s, &input("Round trip")).unwrap();
        let dest = d.path().join("round.json");
        export(&s, made.id, &dest).unwrap();
        let text = std::fs::read_to_string(&dest).unwrap();
        // Settings only: no ids, nothing else.
        assert!(!text.contains("\"id\"") && text.contains(FILE_FORMAT));
        let back = import(&s, &dest).unwrap();
        assert!(!back.builtin);
        assert_ne!(back.id, made.id);
        assert_eq!(back.name, "Round trip (2)");
        let strip = |p: &Preset| PresetInput {
            id: None,
            name: String::new(),
            system_prompt: p.system_prompt.clone(),
            temperature: p.temperature,
            top_p: p.top_p,
            top_k: p.top_k,
            min_p: p.min_p,
            repeat_penalty: p.repeat_penalty,
            max_tokens: p.max_tokens,
            context_size: p.context_size,
        };
        assert_eq!(strip(&back), strip(&made));
        // A built-in exports and imports as a custom preset too.
        let b = named(&s, "Precise");
        let dest = d.path().join("precise.json");
        export(&s, b.id, &dest).unwrap();
        let back = import(&s, &dest).unwrap();
        assert_eq!((back.builtin, back.name.as_str()), (false, "Precise (2)"));
        assert_eq!(back.temperature, Some(0.2));
    }

    #[test]
    fn export_and_import_refuse_network_paths_and_other_extensions() {
        let (d, _k, s) = fresh();
        let id = named(&s, "Balanced").id;
        for p in [
            r"\\server\share\x.json",
            r"\\?\C:\x.json",
            r"\\.\pipe\x.json",
            "//server/share/x.json",
        ] {
            let e = plain(export(&s, id, Path::new(p)).unwrap_err());
            assert_eq!(e, crate::chat::export::MSG_REMOTE_DEST);
            let e = plain(import(&s, Path::new(p)).unwrap_err());
            assert_eq!(e, MSG_IMPORT_REMOTE);
        }
        assert_eq!(
            plain(export(&s, id, Path::new("x.json")).unwrap_err()),
            MSG_BAD_DEST
        );
        for name in ["x.exe", "x.txt", "x", "x.json.exe"] {
            let dest = d.path().join(name);
            assert_eq!(plain(export(&s, id, &dest).unwrap_err()), MSG_NOT_JSON);
            assert!(!dest.exists());
        }
        assert_eq!(plain(export(&s, id, d.path()).unwrap_err()), MSG_BAD_DEST);
        // Letter case does not matter.
        assert!(export(&s, id, &d.path().join("OK.JSON")).is_ok());
    }

    #[test]
    fn a_preset_that_pages_use_cannot_be_deleted() {
        let (_d, _k, s) = fresh();
        let mine = save(&s, &input("Mine")).unwrap();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let streams = std::sync::Arc::new(ActiveStreams::default());
        apply_page_preset(&s, &streams, c, mine.id).unwrap();
        let msg = plain(delete(&s, mine.id).unwrap_err());
        assert!(msg.starts_with("One page uses this preset."), "{msg}");
        let c2 = create_conversation(&s, "t2", None, None).unwrap();
        apply_page_preset(&s, &streams, c2, mine.id).unwrap();
        assert!(plain(delete(&s, mine.id).unwrap_err()).starts_with("2 pages"));
        assert!(get(&s, mine.id).is_ok());
        // Once the pages move on, it can go.
        let b = named(&s, "Balanced").id;
        apply_page_preset(&s, &streams, c, b).unwrap();
        apply_page_preset(&s, &streams, c2, b).unwrap();
        delete(&s, mine.id).unwrap();
        // An id left behind by older data reads as Balanced.
        assert_eq!(for_page(&s, Some(c)).unwrap().name, "Balanced");
    }

    #[test]
    fn a_presets_context_wins_and_the_settings_override_is_the_fallback() {
        let (_d, _k, s) = fresh();
        let streams = std::sync::Arc::new(ActiveStreams::default());
        let c = create_conversation(&s, "t", None, None).unwrap();
        let other = create_conversation(&s, "u", None, None).unwrap();
        // Nothing set anywhere: automatic.
        assert_eq!(context_request(&s, Some(c)), None);
        assert_eq!(context_request(&s, None), None);
        // Only the Settings override: it is used.
        settings::set(&s, CONTEXT_OVERRIDE, &4096u32).unwrap();
        assert_eq!(context_request(&s, Some(c)), Some(4096));
        // The page's preset has a size: it wins, for that page only.
        let mut big = input("Long");
        big.context_size = Some(16384);
        let long = save(&s, &big).unwrap();
        apply_page_preset(&s, &streams, c, long.id).unwrap();
        assert_eq!(context_request(&s, Some(c)), Some(16384));
        assert_eq!(context_request(&s, Some(other)), Some(4096));
        assert_eq!(context_request(&s, None), Some(4096));
        // A preset with no size leaves the override in charge.
        let mut none = input("Plain");
        none.context_size = None;
        let plain_p = save(&s, &none).unwrap();
        apply_page_preset(&s, &streams, c, plain_p.id).unwrap();
        assert_eq!(context_request(&s, Some(c)), Some(4096));
    }
}
