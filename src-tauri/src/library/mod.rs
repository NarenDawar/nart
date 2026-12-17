//! The model library: the curated catalog with fit badges, installed
//! models (delete, default), and the model folder.
//!
//! Plain functions over `Store` so they test without Tauri; the commands in
//! `commands/library.rs` unwrap app state and call them.

pub mod fit;
pub mod hf;

use crate::catalog::{Catalog, CatalogModel};
use crate::chat::attachments::is_remote_or_device_path;
use crate::chat::service::{ActiveStreams, COMPARE_SLOT};
use crate::commands::first_run::{CALIBRATION, DEFAULT_MODEL_ID, ModelCard};
use crate::compare::MSG_COMPARE_RUNNING;
use crate::engine::calibrate::Calibration;
use crate::error::{AppError, Result};
use crate::hardware::HardwareInfo;
use crate::net::download::human_bytes;
use crate::store::conversations::ModelKind;
use crate::store::conversations::get_engine_choice;
use crate::store::models::{self, InstalledModel};
use crate::store::{Store, settings};
use fit::Fit;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Settings key of the folder model files are kept in.
pub const MODEL_DIR: &str = "model_dir";
/// Free space kept on top of the files when they are copied to another drive.
const MOVE_MARGIN: u64 = 64 * 1024 * 1024;

pub const MSG_IN_USE: &str = "A page is writing a reply with this model right now. Wait for it to finish, or stop it, then delete the model.";
pub const MSG_IS_DEFAULT: &str =
    "This is your default model. Choose another default first, then delete this one.";
pub const MSG_DELETE_FAILED: &str = "The model file could not be deleted. The model may still be loaded. Close the app, open it again, and delete the model before you start a chat.";
pub const MSG_NOT_INSTALLED: &str = "That model is not installed.";
pub const MSG_FILE_MISSING: &str = "That model's file is missing from the model folder. Download it again, or choose another model.";
pub const MSG_DIR_REMOTE: &str = "The model folder must be on this computer. Choose a folder on one of its drives, not a network location.";
pub const MSG_DIR_RELATIVE: &str = "Choose a full folder path, such as D:\\Models.";
pub const MSG_DIR_NOT_FOLDER: &str =
    "That is a file, not a folder. Choose a folder for the models.";
pub const MSG_DIR_CREATE: &str = "The folder could not be created. Check the path and that the drive is not read-only, then try again.";
pub const MSG_MOVE_FAILED: &str = "The model files could not be moved, so nothing was changed. Check that the drive has free space and that no other program is using the files, then try again.";

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryEntry {
    pub model: ModelCard,
    pub badge: Fit,
    /// The words for `badge`, so the screen never rewrites them.
    pub badge_label: String,
    /// Only after the speed check ran on this PC.
    pub est_tokens_per_sec: Option<f32>,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InstalledView {
    pub id: i64,
    pub name: String,
    pub file: String,
    pub repo: String,
    pub quant: Option<String>,
    pub size_bytes: u64,
    pub license: Option<String>,
    pub installed_at: i64,
    pub last_used: Option<i64>,
    pub is_default: bool,
    /// False when the file was deleted or moved outside the app.
    pub file_present: bool,
    /// The model's catalog entry has a picture add-on it can download.
    pub sees_pictures: bool,
    /// The picture add-on is on this computer.
    pub addon_ready: bool,
    /// The picture add-on's download size, when the model has one.
    pub addon_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LibraryView {
    pub catalog: Vec<LibraryEntry>,
    pub installed: Vec<InstalledView>,
    pub model_dir: String,
}

/// The model folder from settings, when one was chosen.
pub fn configured_model_dir(store: &Store) -> Option<PathBuf> {
    settings::get::<String>(store, MODEL_DIR)
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// The installed model new pages use, if one is chosen and still installed.
/// The setting holds a catalog id, or `installed:<row id>` for a model that
/// is not in the catalog.
pub fn default_installed_id(store: &Store, catalog: &Catalog) -> Option<i64> {
    let raw: String = settings::get(store, DEFAULT_MODEL_ID).ok().flatten()?;
    let installed = models::list_installed(store).ok()?;
    let row = match raw.strip_prefix("installed:") {
        Some(n) => {
            let id: i64 = n.parse().ok()?;
            installed.into_iter().find(|m| m.id == id)
        }
        None => {
            let cm = catalog.get(&raw)?;
            installed
                .into_iter()
                .find(|m| m.file == cm.file && m.repo == cm.repo)
        }
    };
    row.filter(|m| Path::new(&m.path).is_file()).map(|m| m.id)
}

/// The catalog entry an installed row came from, if any.
pub(crate) fn catalog_entry_of<'a>(
    catalog: &'a Catalog,
    m: &InstalledModel,
) -> Option<&'a CatalogModel> {
    catalog
        .models
        .iter()
        .find(|c| c.file == m.file && c.repo == m.repo)
}

/// The picture add-on saved beside model file `model_path`:
/// "<model file stem>.mmproj-F16.gguf" in the same folder.
pub fn addon_path(model_path: &Path) -> PathBuf {
    let stem = model_path.file_stem().unwrap_or_default();
    model_path.with_file_name(format!("{}.mmproj-F16.gguf", stem.to_string_lossy()))
}

/// `addon_path` when the model's catalog entry has a projector and that file
/// exists; else None. This is what "the model can see now" means.
pub fn ready_addon(catalog: &Catalog, m: &InstalledModel) -> Option<PathBuf> {
    let cm = catalog_entry_of(catalog, m)?;
    cm.projector.as_ref()?;
    let path = addon_path(Path::new(&m.path));
    path.is_file().then_some(path)
}

/// How an installed model is named on screen: its catalog name, else its
/// file name without `.gguf`.
pub fn model_name(catalog: &Catalog, m: &InstalledModel) -> String {
    catalog_entry_of(catalog, m)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| m.file.trim_end_matches(".gguf").to_string())
}

/// Settings key of the names of deleted models, by model id. Model ids are
/// never reused (migration 003), so a page that used a deleted model can
/// still say which one it was.
pub const DELETED_MODEL_NAMES: &str = "deleted_model_names";

/// The name a deleted model had, if it was recorded.
pub fn deleted_model_name(store: &Store, id: i64) -> Option<String> {
    settings::get::<std::collections::BTreeMap<String, String>>(store, DELETED_MODEL_NAMES)
        .ok()
        .flatten()
        .and_then(|m| m.get(&id.to_string()).cloned())
}

fn remember_deleted_name(store: &Store, id: i64, name: &str) -> Result<()> {
    let mut names: std::collections::BTreeMap<String, String> =
        settings::get(store, DELETED_MODEL_NAMES)
            .ok()
            .flatten()
            .unwrap_or_default();
    names.insert(id.to_string(), name.to_string());
    settings::set(store, DELETED_MODEL_NAMES, &names)
}

/// The speed check, with its model filled in for a check saved before that
/// was recorded: it ran on the default model then.
pub(crate) fn calibration_for_estimates(store: &Store, catalog: &Catalog) -> Option<Calibration> {
    let mut c: Calibration = settings::get(store, CALIBRATION).ok().flatten()?;
    c.model_params_b = c.model_params_b.or(Some(catalog.default_model().params_b));
    Some(c)
}

pub fn library_view(
    store: &Store,
    catalog: &Catalog,
    hw: &HardwareInfo,
    model_dir: &Path,
) -> Result<LibraryView> {
    let installed = models::list_installed(store)?;
    let calibration = calibration_for_estimates(store, catalog);
    let entries = catalog
        .models
        .iter()
        .map(|cm| {
            let ctx = fit::FIT_CONTEXT_TOKENS.min(cm.max_context);
            let (badge, speed) = fit::estimate(cm.size_bytes, ctx, cm.params_b, hw, calibration);
            LibraryEntry {
                model: cm.into(),
                badge,
                badge_label: badge.label().to_string(),
                est_tokens_per_sec: speed,
                installed: installed
                    .iter()
                    .any(|m| m.file == cm.file && m.repo == cm.repo),
            }
        })
        .collect();
    let default = default_installed_id(store, catalog);
    let installed = installed
        .iter()
        .map(|m| {
            let entry = catalog_entry_of(catalog, m);
            InstalledView {
                id: m.id,
                name: model_name(catalog, m),
                file: m.file.clone(),
                repo: m.repo.clone(),
                quant: m.quant.clone(),
                size_bytes: u64::try_from(m.size_bytes).unwrap_or(0),
                license: m.license.clone(),
                installed_at: m.installed_at,
                last_used: m.last_used,
                is_default: default == Some(m.id),
                file_present: Path::new(&m.path).is_file(),
                sees_pictures: entry.is_some_and(|c| c.projector.is_some()),
                addon_ready: ready_addon(catalog, m).is_some(),
                addon_bytes: entry
                    .and_then(|c| c.projector.as_ref())
                    .map(|p| p.size_bytes),
            }
        })
        .collect();
    Ok(LibraryView {
        catalog: entries,
        installed,
        model_dir: model_dir.to_string_lossy().into_owned(),
    })
}

/// Makes an installed model the default for new pages.
pub fn set_default_model(store: &Store, catalog: &Catalog, id: i64) -> Result<()> {
    let row = models::get(store, id).map_err(|e| match e {
        AppError::NotFound => AppError::Invalid(MSG_NOT_INSTALLED.into()),
        other => other,
    })?;
    if !Path::new(&row.path).is_file() {
        return Err(AppError::Invalid(MSG_FILE_MISSING.into()));
    }
    let value = match catalog_entry_of(catalog, &row) {
        Some(cm) => cm.id.clone(),
        None => format!("installed:{id}"),
    };
    settings::set(store, DEFAULT_MODEL_ID, &value)
}

/// Deletes an installed model's file and its row.
///
/// Refused while a reply is being written with it, while any comparison
/// runs (`MSG_COMPARE_RUNNING`), and for the default
/// model (new pages would be left without one, and pages that follow the
/// default would change model without being asked).
pub fn delete_model(
    store: &Store,
    streams: &ActiveStreams,
    catalog: &Catalog,
    id: i64,
) -> Result<()> {
    let row = check_delete(store, streams, catalog, id)?;
    match std::fs::remove_file(&row.path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            crate::log_error!("model file could not be deleted: {e}");
            return Err(AppError::Invalid(MSG_DELETE_FAILED.into()));
        }
    }
    match std::fs::remove_file(addon_path(Path::new(&row.path))) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => crate::log_error!("picture add-on could not be deleted: {e}"),
    }
    // Pages that used it can still say which model is gone.
    if remember_deleted_name(store, id, &model_name(catalog, &row)).is_err() {
        crate::log_error!("the deleted model's name could not be saved");
    }
    models::remove_installed(store, id)
}

/// `delete_model`'s refusals, checked without touching anything. Returns the
/// model's row when it may be deleted.
pub fn check_delete(
    store: &Store,
    streams: &ActiveStreams,
    catalog: &Catalog,
    id: i64,
) -> Result<InstalledModel> {
    let row = models::get(store, id)?;
    let default = default_installed_id(store, catalog);
    for page in streams.active_conversations() {
        // A comparison is not a page, and its sides may load any model.
        if page == COMPARE_SLOT {
            return Err(AppError::Invalid(MSG_COMPARE_RUNNING.into()));
        }
        // A page that vanished meanwhile is not using anything.
        let Ok(choice) = get_engine_choice(store, page) else {
            continue;
        };
        // A remote page keeps a stale local id; only local pages use files.
        if choice.model_kind == ModelKind::Local && choice.model_id.or(default) == Some(id) {
            return Err(AppError::Invalid(MSG_IN_USE.into()));
        }
    }
    if default == Some(id) {
        return Err(AppError::Invalid(MSG_IS_DEFAULT.into()));
    }
    Ok(row)
}

/// What `set_model_dir` needs from the file system, so tests can make a move
/// fail part way or behave as if the folders were on different drives.
pub trait FileOps {
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64>;
    fn remove(&self, path: &Path) -> std::io::Result<()>;
}

pub struct RealFiles;

impl FileOps for RealFiles {
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::rename(from, to)
    }
    fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
        std::fs::copy(from, to)
    }
    fn remove(&self, path: &Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }
}

/// Moves the model files (and unfinished downloads) from `current` to `new`
/// and points the registry at them. All or nothing: when anything fails,
/// every file is back where it was and the setting is unchanged.
/// `free` is the free space at `new`, `None` when unknown.
pub fn set_model_dir(
    store: &Store,
    files: &dyn FileOps,
    current: &Path,
    new: &Path,
    free: Option<u64>,
) -> Result<PathBuf> {
    if is_remote_or_device_path(new) {
        return Err(AppError::Invalid(MSG_DIR_REMOTE.into()));
    }
    if !new.is_absolute() {
        return Err(AppError::Invalid(MSG_DIR_RELATIVE.into()));
    }
    if new == current {
        return Ok(new.to_path_buf());
    }
    if new.exists() && !new.is_dir() {
        return Err(AppError::Invalid(MSG_DIR_NOT_FOLDER.into()));
    }
    let plan = plan_moves(store, current, new)?;
    if let Some(clash) = plan.iter().find(|m| m.to.exists()) {
        return Err(AppError::Invalid(format!(
            "The new folder already has a file named {}. Choose an empty folder, or move that file away first.",
            clash.to.file_name().unwrap_or_default().to_string_lossy()
        )));
    }
    let created = !new.exists();
    std::fs::create_dir_all(new).map_err(|e| {
        crate::log_error!("model folder could not be created: {e}");
        AppError::Invalid(MSG_DIR_CREATE.into())
    })?;
    let result = move_and_register(store, files, current, new, &plan, free);
    if result.is_err() && created {
        // Only if nothing is left in it.
        let _ = std::fs::remove_dir(new);
    }
    result.map(|()| new.to_path_buf())
}

/// One file to move, and the registry row that points at it (`None` for an
/// unfinished download).
struct Move {
    row: Option<i64>,
    from: PathBuf,
    to: PathBuf,
    bytes: u64,
}

/// The registered model files in `current`, then its unfinished downloads.
fn plan_moves(store: &Store, current: &Path, new: &Path) -> Result<Vec<Move>> {
    let mut plan = Vec::new();
    for m in models::list_installed(store)? {
        let from = PathBuf::from(&m.path);
        let (Some(parent), Some(name)) = (from.parent(), from.file_name()) else {
            continue;
        };
        if parent != current {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&from) else {
            continue;
        };
        if meta.is_file() {
            let addon = addon_path(&from);
            plan.push(Move {
                row: Some(m.id),
                to: new.join(name),
                from,
                bytes: meta.len(),
            });
            if let Ok(addon_md) = std::fs::metadata(&addon)
                && addon_md.is_file()
            {
                plan.push(Move {
                    row: None,
                    to: new.join(addon.file_name().unwrap_or_default()),
                    from: addon,
                    bytes: addon_md.len(),
                });
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(current) {
        let mut parts: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "part"))
            .filter_map(|e| Some((e.path(), e.metadata().ok()?)))
            .filter(|(_, md)| md.is_file())
            .collect();
        parts.sort_by_key(|(p, _)| p.clone());
        for (from, md) in parts {
            plan.push(Move {
                row: None,
                to: new.join(from.file_name().unwrap_or_default()),
                from,
                bytes: md.len(),
            });
        }
    }
    Ok(plan)
}

/// Whether a file can move from `current` to `new` by renaming (the same
/// drive), found by renaming a tiny probe file across.
fn same_drive(files: &dyn FileOps, current: &Path, new: &Path) -> bool {
    let from = current.join(".nart-move.probe");
    let to = new.join(".nart-move.probe");
    if std::fs::write(&from, b"x").is_err() {
        return false;
    }
    let same = files.rename(&from, &to).is_ok();
    let _ = std::fs::remove_file(if same { &to } else { &from });
    same
}

fn move_and_register(
    store: &Store,
    files: &dyn FileOps,
    current: &Path,
    new: &Path,
    plan: &[Move],
    free: Option<u64>,
) -> Result<()> {
    let failed = |what: &str, e: &dyn std::fmt::Display| {
        crate::log_error!("model folder move failed ({what}): {e}");
        AppError::Invalid(MSG_MOVE_FAILED.into())
    };
    let rows: Vec<(i64, String)> = plan
        .iter()
        .filter_map(|m| Some((m.row?, m.to.to_string_lossy().into_owned())))
        .collect();
    let save = || -> Result<()> {
        let mut conn = store.conn();
        let tx = conn.transaction()?;
        for (id, path) in &rows {
            tx.execute(
                "UPDATE models SET path = ?1 WHERE id = ?2",
                rusqlite::params![path, id],
            )?;
        }
        tx.execute(
            "INSERT INTO settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            rusqlite::params![MODEL_DIR, serde_json::to_string(&new.to_string_lossy())?],
        )?;
        tx.commit()?;
        Ok(())
    };
    if plan.is_empty() {
        return save();
    }
    if same_drive(files, current, new) {
        // Renaming is instant and needs no space. Undo in reverse on failure.
        let mut done: Vec<&Move> = Vec::new();
        let mut outcome = Ok(());
        for m in plan {
            match files.rename(&m.from, &m.to) {
                Ok(()) => done.push(m),
                Err(e) => {
                    outcome = Err(failed("rename", &e));
                    break;
                }
            }
        }
        if outcome.is_ok()
            && let Err(e) = save()
        {
            outcome = Err(e);
        }
        if outcome.is_err() {
            for m in done.iter().rev() {
                if let Err(e) = files.rename(&m.to, &m.from) {
                    crate::log_error!("model file could not be put back: {e}");
                }
            }
        }
        return outcome;
    }
    // Another drive: copy everything first, switch over, then delete the
    // originals. The originals stay until the copies are in place.
    let total: u64 = plan.iter().map(|m| m.bytes).sum();
    if let Some(free) = free
        && free < total.saturating_add(MOVE_MARGIN)
    {
        return Err(AppError::DiskFull(format!(
            "Moving the models needs about {} of free space in the new folder and it has {}. Free up some space or choose another folder. Nothing was moved.",
            human_bytes(total.saturating_add(MOVE_MARGIN)),
            human_bytes(free)
        )));
    }
    let mut copied: Vec<&Move> = Vec::new();
    let mut outcome = Ok(());
    for m in plan {
        let ok = match files.copy(&m.from, &m.to) {
            Ok(n) if n == m.bytes => Ok(()),
            Ok(_) => Err(std::io::Error::other("copy has the wrong size")),
            Err(e) => Err(e),
        };
        // A failed copy may leave part of the file.
        copied.push(m);
        if let Err(e) = ok {
            outcome = Err(failed("copy", &e));
            break;
        }
    }
    if outcome.is_ok()
        && let Err(e) = save()
    {
        outcome = Err(e);
    }
    if outcome.is_err() {
        for m in &copied {
            let _ = files.remove(&m.to);
        }
        return outcome;
    }
    for m in plan {
        if let Err(e) = files.remove(&m.from) {
            // The copy is in use already; the original is only wasted space.
            crate::log_error!("old model file could not be removed after the move: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{self, CatalogRole};
    use crate::chat::service::{ActiveStreams, COMPARE_SLOT};
    use crate::compare::MSG_COMPARE_RUNNING;
    use crate::store::conversations::{EngineChoice, create_conversation, set_engine_choice};
    use crate::store::testutil::fresh;
    use std::sync::Arc;

    const GIB: u64 = 1 << 30;

    fn pc(ram_gib: u64) -> HardwareInfo {
        HardwareInfo {
            gpus: vec![],
            total_ram_bytes: ram_gib * GIB,
            available_ram_bytes: ram_gib * GIB / 2,
            free_disk_bytes: Some(500 * GIB),
            cpu_name: "Test CPU".into(),
            cpu_threads: 8,
        }
    }

    /// Registers `m` as installed with a small stand-in file in `dir`.
    fn install(store: &Store, m: &CatalogModel, dir: &Path, bytes: &[u8]) -> i64 {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(&m.file);
        std::fs::write(&path, bytes).unwrap();
        models::register_installed(
            store,
            InstalledModel {
                id: 0,
                source: "catalog".into(),
                repo: m.repo.clone(),
                file: m.file.clone(),
                quant: Some("Q4_K_M".into()),
                size_bytes: bytes.len() as i64,
                license: Some(m.license.clone()),
                path: path.to_string_lossy().into_owned(),
                sha256: m.sha256.clone(),
                installed_at: 0,
                last_used: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn catalog_entries_are_pinned_and_unique() {
        let c = catalog::load();
        let library_entries = c
            .models
            .iter()
            .filter(|m| m.role == CatalogRole::Library)
            .count();
        assert!((4..=6).contains(&library_entries), "{library_entries}");
        let mut ids = std::collections::HashSet::new();
        let mut files = std::collections::HashSet::new();
        for m in &c.models {
            assert!(ids.insert(m.id.clone()), "duplicate id {}", m.id);
            assert!(files.insert(m.file.clone()), "duplicate file {}", m.file);
            let segs: Vec<&str> = m.url.path_segments().unwrap().collect();
            let rev = segs[segs.len() - 2];
            assert!(
                rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit()),
                "{}: {rev}",
                m.id
            );
            assert!(
                m.url.path().starts_with(&format!("/{}/resolve/", m.repo)),
                "{}",
                m.id
            );
            assert!(["Apache-2.0", "MIT"].contains(&m.license.as_str()));
            assert!(m.file.ends_with(".gguf") && !m.file.contains(['/', '\\']));
        }
        // Small, mid and large.
        let sizes: Vec<u64> = c.models.iter().map(|m| m.size_bytes).collect();
        assert!(*sizes.iter().min().unwrap() < GIB);
        assert!(*sizes.iter().max().unwrap() > 10 * GIB);
        // The library entries are extra: first run still has one of each.
        assert!(c.models.iter().any(|m| m.role == CatalogRole::Library));
    }

    #[test]
    fn view_gives_every_entry_a_badge_and_marks_installed() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let fallback = c.fallback_model().clone();
        install(&s, &fallback, &d.path().join("models"), b"tiny");
        let v = library_view(&s, &c, &pc(16), &d.path().join("models")).unwrap();
        assert_eq!(v.catalog.len(), c.models.len());
        let get = |id: &str| v.catalog.iter().find(|e| e.model.id == id).unwrap();
        // 16 GB leaves 12 GiB: the small ones run, the 27 B one cannot.
        assert_eq!(get("qwen3.5-0.8b-q4km").badge, Fit::RunsWell);
        assert_eq!(get("qwen3.5-27b-q4km").badge, Fit::TooBig);
        assert_eq!(get("qwen3.5-27b-q4km").badge_label, "Too big for this PC");
        assert!(v.catalog.iter().all(|e| e.est_tokens_per_sec.is_none()));
        assert!(get(&fallback.id).installed);
        assert!(!get("qwen3.5-9b-q4km").installed);
        assert_eq!(v.installed.len(), 1);
        assert_eq!(v.installed[0].name, fallback.name);
        assert!(v.installed[0].file_present);
        assert_eq!(v.model_dir, d.path().join("models").to_string_lossy());
    }

    #[test]
    fn view_scales_speed_from_the_speed_check() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let measured = Calibration {
            tokens_per_sec: 20.0,
            tokens: 64,
            millis: 4000,
            cpu_only: false,
            model_params_b: Some(4.0),
        };
        settings::set(&s, CALIBRATION, &measured).unwrap();
        let v = library_view(&s, &c, &pc(64), d.path()).unwrap();
        let e = v.catalog.iter().find(|e| e.model.id == "qwen3.5-9b-q4km");
        let speed = e.unwrap().est_tokens_per_sec.unwrap();
        assert!((speed - 20.0 * 4.0 / 9.0).abs() < 1e-3, "{speed}");
        // A check saved before the model was recorded counts as the default's.
        let old = Calibration {
            model_params_b: None,
            ..measured
        };
        settings::set(&s, CALIBRATION, &old).unwrap();
        let v = library_view(&s, &c, &pc(64), d.path()).unwrap();
        let def = c.default_model();
        let e = v.catalog.iter().find(|e| e.model.id == def.id).unwrap();
        assert_eq!(e.est_tokens_per_sec, Some(20.0));
    }

    #[test]
    fn default_model_follows_the_setting_and_the_file() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let a = install(&s, c.default_model(), &dir, b"aaaa");
        let b = install(&s, c.fallback_model(), &dir, b"bb");
        assert_eq!(default_installed_id(&s, &c), None);
        set_default_model(&s, &c, b).unwrap();
        assert_eq!(default_installed_id(&s, &c), Some(b));
        assert_eq!(
            settings::get::<String>(&s, DEFAULT_MODEL_ID).unwrap(),
            Some(c.fallback_model().id.clone())
        );
        let v = library_view(&s, &c, &pc(16), &dir).unwrap();
        assert!(v.installed.iter().find(|m| m.id == b).unwrap().is_default);
        assert!(!v.installed.iter().find(|m| m.id == a).unwrap().is_default);
        // A model that is not installed, or whose file is gone, is refused.
        assert!(matches!(
            set_default_model(&s, &c, 999),
            Err(AppError::Invalid(m)) if m == MSG_NOT_INSTALLED
        ));
        std::fs::remove_file(dir.join(&c.default_model().file)).unwrap();
        assert!(matches!(
            set_default_model(&s, &c, a),
            Err(AppError::Invalid(m)) if m == MSG_FILE_MISSING
        ));
        assert_eq!(default_installed_id(&s, &c), Some(b));
    }

    #[test]
    fn delete_model_refused_while_streaming() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let keep = install(&s, c.default_model(), &dir, b"default");
        let other = install(&s, c.fallback_model(), &dir, b"other");
        set_default_model(&s, &c, keep).unwrap();
        let streams = Arc::new(ActiveStreams::default());
        // A page that chose `other` is writing a reply.
        let page = create_conversation(&s, "t", None, None).unwrap();
        set_engine_choice(
            &s,
            page,
            &EngineChoice {
                model_kind: ModelKind::Local,
                model_id: Some(other),
                remote_engine_id: None,
                remote_model: None,
                preset_id: None,
            },
        )
        .unwrap();
        let guard = streams.reserve(page).unwrap();
        let err = delete_model(&s, &streams, &c, other).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_IN_USE));
        // Nothing was touched: file and row are still there.
        assert!(dir.join(&c.fallback_model().file).is_file());
        assert_eq!(models::list_installed(&s).unwrap().len(), 2);
        // A page on another model does not block it.
        let page2 = create_conversation(&s, "t2", None, None).unwrap();
        let g2 = streams.reserve(page2).unwrap();
        drop(guard);
        delete_model(&s, &streams, &c, other).unwrap();
        drop(g2);
        assert!(!dir.join(&c.fallback_model().file).exists());
        assert_eq!(models::list_installed(&s).unwrap().len(), 1);
        assert!(matches!(
            delete_model(&s, &streams, &c, other),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn delete_model_refused_for_the_default_and_tolerates_a_missing_file() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let a = install(&s, c.default_model(), &dir, b"default");
        let b = install(&s, c.fallback_model(), &dir, b"other");
        set_default_model(&s, &c, a).unwrap();
        let streams = ActiveStreams::default();
        assert!(matches!(
            delete_model(&s, &streams, &c, a),
            Err(AppError::Invalid(m)) if m == MSG_IS_DEFAULT
        ));
        assert!(dir.join(&c.default_model().file).is_file());
        // A file that is already gone still lets the row go.
        std::fs::remove_file(dir.join(&c.fallback_model().file)).unwrap();
        delete_model(&s, &streams, &c, b).unwrap();
        assert_eq!(models::list_installed(&s).unwrap().len(), 1);
    }

    #[test]
    fn addon_path_sits_beside_the_model_file() {
        let p = addon_path(Path::new("C:/m/Qwen3.5-4B-Q4_K_M.gguf"));
        assert_eq!(p.parent(), Some(Path::new("C:/m")));
        assert_eq!(
            p.file_name().unwrap().to_string_lossy(),
            "Qwen3.5-4B-Q4_K_M.mmproj-F16.gguf"
        );
    }

    #[test]
    fn delete_model_removes_the_picture_addon_too() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let keep = install(&s, c.default_model(), &dir, b"default");
        let other = install(&s, c.fallback_model(), &dir, b"other");
        set_default_model(&s, &c, keep).unwrap();
        let row = models::get(&s, other).unwrap();
        let addon = addon_path(Path::new(&row.path));
        std::fs::write(&addon, b"addon").unwrap();
        let streams = ActiveStreams::default();
        delete_model(&s, &streams, &c, other).unwrap();
        assert!(!addon.exists());
    }

    #[test]
    fn a_remote_page_does_not_block_delete() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let keep = install(&s, c.default_model(), &dir, b"default");
        let other = install(&s, c.fallback_model(), &dir, b"other");
        set_default_model(&s, &c, keep).unwrap();
        let streams = Arc::new(ActiveStreams::default());
        let page = create_conversation(&s, "t", None, None).unwrap();
        // A remote page keeps a stale local model id; it does not use it.
        set_engine_choice(
            &s,
            page,
            &EngineChoice {
                model_kind: ModelKind::Remote,
                model_id: Some(other),
                remote_engine_id: None,
                remote_model: Some("big".into()),
                preset_id: None,
            },
        )
        .unwrap();
        let _g = streams.reserve(page).unwrap();
        delete_model(&s, &streams, &c, other).unwrap();
    }

    #[test]
    fn delete_model_refused_while_a_comparison_runs() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let keep = install(&s, c.default_model(), &dir, b"default");
        let other = install(&s, c.fallback_model(), &dir, b"other");
        set_default_model(&s, &c, keep).unwrap();
        let streams = Arc::new(ActiveStreams::default());
        let compare = streams.reserve(COMPARE_SLOT).unwrap();
        let err = delete_model(&s, &streams, &c, other).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_COMPARE_RUNNING));
        assert!(matches!(
            check_delete(&s, &streams, &c, other),
            Err(AppError::Invalid(m)) if m == MSG_COMPARE_RUNNING
        ));
        // Nothing was touched.
        assert!(dir.join(&c.fallback_model().file).is_file());
        assert_eq!(models::list_installed(&s).unwrap().len(), 2);
        // Once it ends, the delete goes ahead.
        drop(compare);
        delete_model(&s, &streams, &c, other).unwrap();
        assert!(!dir.join(&c.fallback_model().file).exists());
    }

    #[test]
    fn slot_readers_tolerate_the_compare_slot() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let dir = d.path().join("models");
        let keep = install(&s, c.default_model(), &dir, b"default");
        set_default_model(&s, &c, keep).unwrap();
        let streams = Arc::new(ActiveStreams::default());
        let _compare = streams.reserve(COMPARE_SLOT).unwrap();
        assert!(streams.is_active(COMPARE_SLOT));
        assert_eq!(streams.active_conversations(), vec![COMPARE_SLOT]);
        assert!(!streams.is_idle());
        // Marking and the "is the engine in use" check take any slot key.
        streams.mark_engine(COMPARE_SLOT, 7);
        assert_eq!(streams.engine_users(7, None), vec![COMPARE_SLOT]);
        assert!(streams.engine_users(7, Some(COMPARE_SLOT)).is_empty());
        // A comparison is never a remote reply, and looking it up as a page
        // does not fail.
        assert!(!crate::engine::router::remote_reply_in_flight(&s, &streams));
        // Deleting a model is refused plainly, never with a lookup error.
        assert!(matches!(
            check_delete(&s, &streams, &c, keep),
            Err(AppError::Invalid(m)) if m == MSG_COMPARE_RUNNING
        ));
        // Deleting a page is not blocked by the comparison.
        let page = create_conversation(&s, "t", None, None).unwrap();
        crate::commands::conversations::delete(&s, &streams, page).unwrap();
    }

    // ---- set_model_dir

    /// Two installed models with files in `old`; returns their ids.
    fn two_models(s: &Store, old: &Path) -> (i64, i64) {
        let c = catalog::load();
        let a = install(s, c.default_model(), old, b"first model");
        let b = install(s, c.fallback_model(), old, b"second");
        (a, b)
    }

    fn paths(s: &Store) -> Vec<String> {
        models::list_installed(s)
            .unwrap()
            .into_iter()
            .map(|m| m.path)
            .collect()
    }

    /// Files that can fail on the Nth rename or copy, or pretend the two
    /// folders are on different drives (every rename fails).
    struct Flaky {
        fail_nth_move: Option<usize>,
        different_drive: bool,
        moves: std::cell::Cell<usize>,
    }

    impl Flaky {
        fn new(fail_nth_move: Option<usize>, different_drive: bool) -> Self {
            Flaky {
                fail_nth_move,
                different_drive,
                moves: Default::default(),
            }
        }
        fn step(&self) -> std::io::Result<()> {
            let n = self.moves.get() + 1;
            self.moves.set(n);
            if self.fail_nth_move == Some(n) {
                return Err(std::io::Error::other("disk gremlin"));
            }
            Ok(())
        }
    }

    impl FileOps for Flaky {
        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            if self.different_drive {
                return Err(std::io::Error::other("not the same drive"));
            }
            // The probe is not a move of a model; only count real files.
            if from.extension().is_some_and(|e| e != "probe") {
                self.step()?;
            }
            std::fs::rename(from, to)
        }
        fn copy(&self, from: &Path, to: &Path) -> std::io::Result<u64> {
            self.step()?;
            std::fs::copy(from, to)
        }
        fn remove(&self, path: &Path) -> std::io::Result<()> {
            std::fs::remove_file(path)
        }
    }

    #[test]
    fn set_model_dir_moves_files_or_changes_nothing() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let old = d.path().join("models");
        let new = d.path().join("elsewhere").join("my models");
        let (a, b) = two_models(&s, &old);
        std::fs::write(old.join("Half.part"), b"partial").unwrap();
        let before = paths(&s);

        // The second file fails to move: the first goes back, nothing changed.
        let err = set_model_dir(&s, &Flaky::new(Some(2), false), &old, &new, None).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_MOVE_FAILED));
        assert_eq!(paths(&s), before);
        assert!(old.join(&c.default_model().file).is_file());
        assert!(old.join(&c.fallback_model().file).is_file());
        assert!(old.join("Half.part").is_file());
        assert_eq!(configured_model_dir(&s), None);
        assert!(!new.exists(), "a folder the move created is removed again");

        // It works when nothing fails.
        let got = set_model_dir(&s, &RealFiles, &old, &new, None).unwrap();
        assert_eq!(got, new);
        for m in models::list_installed(&s).unwrap() {
            assert_eq!(Path::new(&m.path).parent().unwrap(), new);
            assert!(Path::new(&m.path).is_file());
        }
        assert!(new.join("Half.part").is_file());
        assert!(!old.join(&c.default_model().file).exists());
        assert!(!old.join("Half.part").exists());
        assert_eq!(configured_model_dir(&s), Some(new.clone()));
        assert_eq!(models::get(&s, a).unwrap().file, c.default_model().file);
        let _ = b;

        // The same folder again is a no-op.
        assert_eq!(
            set_model_dir(&s, &RealFiles, &new, &new, None).unwrap(),
            new
        );
    }

    #[test]
    fn set_model_dir_between_drives_copies_then_removes() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let old = d.path().join("models");
        let new = d.path().join("other drive");
        two_models(&s, &old);
        let total = (b"first model".len() + b"second".len()) as u64;
        // Not enough room: refused before any copy, nothing created.
        let err = set_model_dir(&s, &Flaky::new(None, true), &old, &new, Some(total)).unwrap_err();
        assert!(matches!(err, AppError::DiskFull(_)), "{err:?}");
        assert!(!new.exists());
        assert!(old.join(&c.default_model().file).is_file());
        // A copy that fails part way leaves the sources and removes the copies.
        let before = paths(&s);
        let err =
            set_model_dir(&s, &Flaky::new(Some(2), true), &old, &new, Some(10 * GIB)).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_MOVE_FAILED));
        assert_eq!(paths(&s), before);
        assert!(old.join(&c.default_model().file).is_file());
        assert!(old.join(&c.fallback_model().file).is_file());
        assert!(!new.join(&c.default_model().file).exists());
        // With room and no failure the files end up in the new folder only.
        set_model_dir(&s, &Flaky::new(None, true), &old, &new, Some(10 * GIB)).unwrap();
        assert!(new.join(&c.default_model().file).is_file());
        assert!(!old.join(&c.default_model().file).exists());
        assert!(!old.join(&c.fallback_model().file).exists());
        assert_eq!(configured_model_dir(&s), Some(new));
    }

    #[test]
    fn set_model_dir_carries_the_picture_addon() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let old = d.path().join("models");
        let new = d.path().join("moved models");
        let id = install(&s, c.default_model(), &old, b"model");
        let row = models::get(&s, id).unwrap();
        let addon = addon_path(Path::new(&row.path));
        std::fs::write(&addon, b"addon").unwrap();

        let v = library_view(&s, &c, &pc(16), &old).unwrap();
        assert!(v.installed[0].sees_pictures);
        assert!(v.installed[0].addon_ready);
        assert_eq!(
            v.installed[0].addon_bytes,
            c.default_model().projector.as_ref().map(|p| p.size_bytes)
        );

        set_model_dir(&s, &RealFiles, &old, &new, None).unwrap();
        let moved = addon_path(&new.join(&c.default_model().file));
        assert!(moved.is_file());
        assert!(!addon.exists());
    }

    #[test]
    fn set_model_dir_refuses_bad_places_and_name_clashes() {
        let (d, _k, s) = fresh();
        let c = catalog::load();
        let old = d.path().join("models");
        two_models(&s, &old);
        let before = paths(&s);
        for bad in ["\\\\server\\share\\models", "//server/share/models"] {
            let err = set_model_dir(&s, &RealFiles, &old, Path::new(bad), None).unwrap_err();
            assert!(
                matches!(err, AppError::Invalid(m) if m == MSG_DIR_REMOTE),
                "{bad}"
            );
        }
        let err = set_model_dir(&s, &RealFiles, &old, Path::new("relative/dir"), None).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_DIR_RELATIVE));
        let a_file = d.path().join("a file");
        std::fs::write(&a_file, b"x").unwrap();
        let err = set_model_dir(&s, &RealFiles, &old, &a_file, None).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_DIR_NOT_FOLDER));
        // A different file of the same name is never overwritten.
        let busy = d.path().join("busy");
        std::fs::create_dir_all(&busy).unwrap();
        std::fs::write(busy.join(&c.fallback_model().file), b"someone else's").unwrap();
        let err = set_model_dir(&s, &RealFiles, &old, &busy, None).unwrap_err();
        assert!(matches!(err, AppError::Invalid(_)));
        assert_eq!(
            std::fs::read(busy.join(&c.fallback_model().file)).unwrap(),
            b"someone else's"
        );
        assert_eq!(paths(&s), before);
        assert_eq!(configured_model_dir(&s), None);
    }

    #[test]
    fn set_model_dir_with_no_models_just_remembers_the_folder() {
        let (d, _k, s) = fresh();
        let old = d.path().join("models");
        let new = d.path().join("fresh folder");
        set_model_dir(&s, &RealFiles, &old, &new, None).unwrap();
        assert!(new.is_dir());
        assert_eq!(configured_model_dir(&s), Some(new));
    }
}
