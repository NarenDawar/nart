//! Hugging Face search and pinned downloads.
//!
//! Everything here treats what Hugging Face sends as hostile: repo names, file
//! names, sizes, checksums and licenses come from whoever published the repo.
//! So:
//! - Repo, revision and checksum are checked against a fixed shape before they
//!   are used in an address or written to disk.
//! - A file name must be a plain basename of letters, digits and `. _ - +`,
//!   ending in `.gguf`, and nothing Windows treats as a device. Anything else
//!   is skipped from listings and refused for downloads, so a download can
//!   never land outside the model folder or replace a file that is there.
//! - Answers are read through `NetDoor::get_limited`, which caps their size.
//! - Messages and logs say what went wrong in fixed words. They never repeat
//!   a name or text the server sent.
//!
//! A file is always downloaded from the commit the listing was read at (a
//! 40-hex revision), never from a branch name, and the checksum and size come
//! from the API for that commit, read again at download time.

use crate::catalog::{CatalogModel, CatalogRole, HF_ID_PREFIX};
use crate::engine::calibrate::Calibration;
use crate::error::{AppError, Result};
use crate::hardware::HardwareInfo;
use crate::library::fit::{self, Fit};
use crate::net::{NetDoor, Purpose};
use crate::store::{Store, models};
use serde::Serialize;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use url::Url;

/// Where Hugging Face lives. Tests point the functions at a local server.
pub const HF_BASE: &str = "https://huggingface.co";
/// Longest search text sent, in characters.
const MAX_QUERY_CHARS: usize = 100;
/// Most search results returned.
const MAX_RESULTS: usize = 20;
/// Largest answer read from the API.
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
/// Most files listed for one repo.
const MAX_FILES: usize = 100;
/// Most entries looked at in one repo listing.
const MAX_TREE_ENTRIES: usize = 5000;
/// Longest file name taken, in bytes.
const MAX_NAME_BYTES: usize = 200;
/// Longest repo name part, in bytes.
const MAX_REPO_PART_BYTES: usize = 96;
/// A model file larger than this (2 TiB) is not believed.
const MAX_FILE_BYTES: u64 = 2 << 40;
/// Stored for a model whose license is not known; the library shows no license.
pub const UNKNOWN_LICENSE: &str = "unknown";

pub const MSG_BAD_QUERY: &str = "Type a model name or a word to search for.";
pub const MSG_BAD_REPO: &str = "That is not a Hugging Face model name. It looks like owner/name. Search again and pick one from the list.";
pub const MSG_BAD_REVISION: &str =
    "That version of the model is not valid. Open the model again and pick the file from the list.";
pub const MSG_BAD_FILE: &str =
    "That file name is not one this app will save. Pick another file from the list.";
pub const MSG_SPLIT_FILE: &str = "That file is one part of a model split into several files. This app can only use a model that is a single file. Pick another file.";
pub const MSG_FILE_EXISTS: &str = "A file with that name is already in your model folder, or that model is already in your library. Delete the old one first if you want to download it again.";
pub const MSG_FILE_GONE: &str = "That file is not in the list for this version of the model. Open the model again and pick it from the list.";
pub const MSG_GATED_DOWNLOAD: &str = "This model needs a Hugging Face account to download, and this app does not sign in to one. Pick another model.";
pub const MSG_GATED_NOTE: &str = "This model needs a Hugging Face account to download, and this app does not sign in to one, so no files are listed. Pick another model.";
pub const MSG_NOT_FOUND: &str =
    "Hugging Face does not have that model or file. Check the name and try again.";
pub const MSG_NEEDS_ACCOUNT: &str =
    "Hugging Face wants an account for that, and this app does not sign in to one.";
pub const MSG_RATE_LIMIT: &str =
    "Hugging Face is asking for fewer requests right now. Wait a minute and try again.";
pub const MSG_BAD_ANSWER: &str =
    "Hugging Face sent an answer this app could not read. Try again later.";
pub const MSG_MOVED: &str = "Hugging Face answered about a different version of the model than the one asked for, so nothing was downloaded. Try again later.";
pub const MSG_LICENSE_UNKNOWN: &str = "This model does not say what its license allows. Read its page on Hugging Face before you use it for anything beyond trying it out.";
pub const MSG_LICENSE_CUSTOM: &str =
    "This model uses a custom license. Read it on Hugging Face before you use the model.";
pub const MSG_BAD_ID: &str = "That download is not one this app started from Hugging Face.";

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HfRepo {
    /// `owner/name`.
    pub repo: String,
    pub downloads: u64,
    pub likes: u64,
    /// The license name as the repo states it; `None` when it does not say.
    pub license: Option<String>,
    /// A plain warning to show next to the license, when there is something to warn about.
    pub license_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HfFile {
    pub file: String,
    pub size: u64,
    pub quant: Option<String>,
    /// From the API, lowercase hex.
    pub sha256: String,
    /// Billions of parameters, read from the name; `None` when it cannot be.
    pub params_b: Option<f32>,
    /// `None` is "Fit unknown".
    pub badge: Option<Fit>,
    /// The words for `badge`; "Fit unknown" without one.
    pub badge_label: String,
    /// Only after the speed check ran on this PC and the size is known.
    pub est_tokens_per_sec: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HfFiles {
    pub repo: String,
    /// The commit (40 hex characters) the list was read at. Pass it to the
    /// download so the file comes from exactly this version.
    pub revision: String,
    pub license: Option<String>,
    /// A plain warning for the license, shown before the download.
    pub license_note: Option<String>,
    pub files: Vec<HfFile>,
    /// Plain sentences about what was left out of `files` and why.
    pub notes: Vec<String>,
}

pub fn base() -> Url {
    Url::parse(HF_BASE).expect("the Hugging Face address is valid")
}

// ------------------------------------------------------------ validation

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A commit id: 40 lowercase hex characters. Branch names are not accepted.
pub fn valid_revision(s: &str) -> bool {
    is_hex(s, 40)
}

/// A SHA-256 as the API writes it: 64 lowercase hex characters.
pub fn valid_sha256(s: &str) -> bool {
    is_hex(s, 64)
}

/// `owner/name`, each part made of letters, digits, `.`, `_` and `-`.
pub fn valid_repo(s: &str) -> bool {
    let mut parts = s.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    [owner, name].into_iter().all(|p| {
        !p.is_empty()
            && p.len() <= MAX_REPO_PART_BYTES
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            && !p.starts_with('.')
            && !p.contains("..")
    })
}

fn strip_gguf(name: &str) -> &str {
    match name.len().checked_sub(5) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".gguf") => {
            &name[..at]
        }
        _ => name,
    }
}

/// Names Windows opens as devices, whatever follows the first dot.
fn is_device_name(base: &str) -> bool {
    let u = base.to_ascii_uppercase();
    matches!(u.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|p| {
            u.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'0'..=b'9']))
        })
}

/// Whether `name` is a plain `.gguf` file name this app will save.
fn name_ok(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NAME_BYTES {
        return false;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        return false;
    }
    if name.starts_with('.') || name.contains("..") {
        return false;
    }
    let stem = strip_gguf(name);
    if stem.len() == name.len() || stem.is_empty() {
        return false;
    }
    !is_device_name(stem.split('.').next().unwrap_or(stem))
}

/// Refuses a file name that is not a plain basename ending in `.gguf`.
pub fn check_file_name(name: &str) -> Result<()> {
    if name_ok(name) {
        Ok(())
    } else {
        Err(AppError::Invalid(MSG_BAD_FILE.into()))
    }
}

/// "name-00001-of-00003": one part of a split model.
fn is_split(name: &str) -> bool {
    let stem = strip_gguf(name).to_ascii_lowercase();
    let Some((before, after)) = stem.rsplit_once("-of-") else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    before.rsplit('-').next().is_some_and(digits) && before.contains('-') && digits(after)
}

/// An image helper file, not a model that can chat.
fn is_projector(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("mmproj")
}

/// Checks that `name` can be saved in `model_dir`: valid, a single path
/// part, not already there and not already in the library. Creates nothing.
/// Returns where the file will go.
pub fn check_destination(store: &Store, model_dir: &Path, name: &str) -> Result<PathBuf> {
    check_file_name(name)?;
    let mut parts = Path::new(name).components();
    let single = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(p)), None) if p == name
    );
    if !single {
        return Err(AppError::Invalid(MSG_BAD_FILE.into()));
    }
    let dest = model_dir.join(name);
    // `symlink_metadata` so a link left in the folder counts as "there".
    if std::fs::symlink_metadata(&dest).is_ok() {
        return Err(AppError::Invalid(MSG_FILE_EXISTS.into()));
    }
    if let Ok(m) = std::fs::symlink_metadata(dest.with_extension("part"))
        && m.file_type().is_symlink()
    {
        return Err(AppError::Invalid(MSG_FILE_EXISTS.into()));
    }
    if models::list_installed(store)?
        .iter()
        .any(|m| m.file.eq_ignore_ascii_case(name))
    {
        return Err(AppError::Invalid(MSG_FILE_EXISTS.into()));
    }
    Ok(dest)
}

// ------------------------------------------------- names: quant and size

/// "Qwen3-8B-Q4_K_M.gguf" -> "Q4_K_M". Also "model.Q5_K_S.gguf", "IQ3_XS",
/// "BF16" and "F16".
pub fn quant_label(file: &str) -> Option<String> {
    let is_quant = |seg: &str| {
        let u = seg.to_ascii_uppercase();
        if matches!(
            u.as_str(),
            "F16" | "F32" | "BF16" | "FP16" | "FP32" | "MXFP4"
        ) {
            return true;
        }
        let rest = u.strip_prefix("IQ").or_else(|| u.strip_prefix('Q'));
        rest.is_some_and(|r| {
            r.starts_with(|c: char| c.is_ascii_digit())
                && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    };
    strip_gguf(file)
        .split(['-', '.'])
        .rev()
        .find(|seg| is_quant(seg))
        .map(str::to_string)
}

/// Words of a name. `.` between two digits stays inside a word ("0.5B").
fn words(s: &str) -> Vec<&str> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in b.iter().enumerate() {
        let inside = c.is_ascii_alphanumeric()
            || (*c == b'.'
                && i > 0
                && b.get(i + 1).is_some()
                && b[i - 1].is_ascii_digit()
                && b[i + 1].is_ascii_digit());
        match (inside, start) {
            (true, None) => start = Some(i),
            (false, Some(st)) => {
                out.push(&s[st..i]);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

/// "7B" -> (7.0, 'b'), "0.5b" -> (0.5, 'b'), "360M" -> (360.0, 'm').
fn number_unit(w: &str) -> Option<(f32, char)> {
    let unit = w.chars().last()?.to_ascii_lowercase();
    if !matches!(unit, 'b' | 'm') {
        return None;
    }
    let num = &w[..w.len() - 1];
    let shape_ok = num.starts_with(|c: char| c.is_ascii_digit())
        && num.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && num.matches('.').count() <= 1
        && !num.ends_with('.');
    if !shape_ok {
        return None;
    }
    num.parse().ok().map(|v| (v, unit))
}

enum Size {
    Unknown,
    /// A mixture of experts: the number in the name is not what runs.
    Moe,
    Billions(f32),
}

fn size_in(name: &str) -> Size {
    let stem = strip_gguf(name);
    let words = words(stem);
    let moe = words.iter().any(|w| {
        w.eq_ignore_ascii_case("moe")
            // "A3B": active parameters of a mixture of experts.
            || w.strip_prefix(['a', 'A']).and_then(number_unit).is_some()
            // "8x7B": experts times size.
            || w.split_once(['x', 'X']).is_some_and(|(n, s)| {
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && number_unit(s).is_some()
            })
    });
    if moe {
        return Size::Moe;
    }
    let mut billions = Vec::new();
    let mut millions = Vec::new();
    for w in &words {
        match number_unit(w) {
            Some((v, 'b')) if v > 0.0 => billions.push(v),
            Some((v, 'm')) if v >= 50.0 => millions.push(v / 1000.0),
            _ => {}
        }
    }
    let found = if billions.is_empty() {
        millions
    } else {
        billions
    };
    match found.split_first() {
        Some((first, rest)) if rest.iter().all(|v| (v - first).abs() < 1e-6) => {
            Size::Billions(*first)
        }
        _ => Size::Unknown,
    }
}

/// Parameters in billions, read from a file or repo name ("7B", "0.5B",
/// "360M"). `None` for a mixture of experts ("8x7B", "A3B"), several different
/// sizes, or no size at all.
pub fn params_from_name(name: &str) -> Option<f32> {
    match size_in(name) {
        Size::Billions(b) => Some(b),
        Size::Unknown | Size::Moe => None,
    }
}

/// The file name's size, else the repo name's. A mixture of experts in
/// either makes it unknown.
fn params_for(file: &str, repo: &str) -> Option<f32> {
    let repo_name = repo.rsplit('/').next().unwrap_or(repo);
    match (size_in(file), size_in(repo_name)) {
        (Size::Moe, _) | (_, Size::Moe) => None,
        (Size::Billions(b), _) | (Size::Unknown, Size::Billions(b)) => Some(b),
        (Size::Unknown, Size::Unknown) => None,
    }
}

// --------------------------------------------------------------- address

fn url_with(base: &Url, segments: &[&str]) -> Result<Url> {
    let mut u = base.clone();
    u.set_query(None);
    u.set_fragment(None);
    u.path_segments_mut()
        .map_err(|_| AppError::Failed(MSG_BAD_ANSWER.into()))?
        .clear()
        .extend(segments.iter().copied());
    Ok(u)
}

fn repo_url(base: &Url, repo: &str, tail: &[&str]) -> Result<Url> {
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| AppError::Invalid(MSG_BAD_REPO.into()))?;
    let mut segments = vec!["api", "models", owner, name];
    segments.extend_from_slice(tail);
    url_with(base, &segments)
}

async fn fetch_json(door: &NetDoor, url: &Url) -> Result<Value> {
    let (status, body) = door
        .get_limited(url, Purpose::HuggingFaceSearch, MAX_JSON_BYTES)
        .await?;
    match status {
        200..=299 => {}
        404 => return Err(AppError::Network(MSG_NOT_FOUND.into())),
        401 | 403 => return Err(AppError::Network(MSG_NEEDS_ACCOUNT.into())),
        429 => return Err(AppError::Network(MSG_RATE_LIMIT.into())),
        s => {
            return Err(AppError::Network(format!(
                "Hugging Face answered with an error ({s}). Try again in a little while."
            )));
        }
    }
    serde_json::from_slice(&body).map_err(|_| {
        crate::log_error!("Hugging Face sent an answer that is not valid JSON");
        AppError::Network(MSG_BAD_ANSWER.into())
    })
}

// --------------------------------------------------------------- licenses

/// A license name as repos write them ("apache-2.0", "llama3.1"). Anything
/// else is treated as not stated.
fn clean_license(s: &str) -> Option<String> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
        && !s.eq_ignore_ascii_case(UNKNOWN_LICENSE);
    ok.then(|| s.to_string())
}

/// From the card (`cardData.license`) or else the `license:` tag.
fn license_of(v: &Value) -> Option<String> {
    let card = v.get("cardData").and_then(|c| c.get("license"));
    let from_card = match card {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(a)) => a.first().and_then(Value::as_str),
        _ => None,
    };
    from_card.and_then(clean_license).or_else(|| {
        v.get("tags")?
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .find_map(|t| t.strip_prefix("license:").and_then(clean_license))
    })
}

/// What to warn about before a download, if anything.
fn license_note(license: Option<&str>) -> Option<String> {
    match license {
        None => Some(MSG_LICENSE_UNKNOWN.into()),
        Some(l) if l.eq_ignore_ascii_case("other") => Some(MSG_LICENSE_CUSTOM.into()),
        Some(_) => None,
    }
}

// ---------------------------------------------------------------- search

fn clean_query(q: &str) -> String {
    let cleaned: String = q.chars().filter(|c| !c.is_control()).collect();
    cleaned
        .trim()
        .chars()
        .take(MAX_QUERY_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Searches Hugging Face for GGUF models. The text is capped at 100
/// characters and sent URL-encoded; at most 20 results come back.
pub async fn search(door: &NetDoor, base: &Url, query: &str) -> Result<Vec<HfRepo>> {
    let q = clean_query(query);
    if q.is_empty() {
        return Err(AppError::Invalid(MSG_BAD_QUERY.into()));
    }
    let mut url = url_with(base, &["api", "models"])?;
    url.query_pairs_mut()
        .append_pair("search", &q)
        .append_pair("filter", "gguf")
        .append_pair("limit", &MAX_RESULTS.to_string());
    let v = fetch_json(door, &url).await?;
    let list = v
        .as_array()
        .ok_or_else(|| AppError::Network(MSG_BAD_ANSWER.into()))?;
    Ok(list
        .iter()
        .filter_map(|r| {
            let repo = r.get("id")?.as_str().filter(|id| valid_repo(id))?;
            let license = license_of(r);
            Some(HfRepo {
                repo: repo.to_string(),
                downloads: r.get("downloads").and_then(Value::as_u64).unwrap_or(0),
                likes: r.get("likes").and_then(Value::as_u64).unwrap_or(0),
                license_note: license_note(license.as_deref()),
                license,
            })
        })
        .take(MAX_RESULTS)
        .collect())
}

// ----------------------------------------------------------------- files

struct Info {
    license: Option<String>,
    gated: bool,
}

/// What the repo says about the commit `revision` ("main" or 40 hex). The
/// commit it names is checked: a pinned revision must answer as itself.
async fn fetch_info(
    door: &NetDoor,
    base: &Url,
    repo: &str,
    revision: &str,
) -> Result<(String, Info)> {
    let url = repo_url(base, repo, &["revision", revision])?;
    let v = fetch_json(door, &url).await?;
    let sha = v
        .get("sha")
        .and_then(Value::as_str)
        .filter(|s| valid_revision(s))
        .ok_or_else(|| AppError::Network(MSG_BAD_ANSWER.into()))?
        .to_string();
    if revision != "main" && sha != revision {
        return Err(AppError::Network(MSG_MOVED.into()));
    }
    if v.get("disabled").and_then(Value::as_bool) == Some(true) {
        return Err(AppError::Network(MSG_NOT_FOUND.into()));
    }
    let gated = match v.get("gated") {
        Some(Value::Bool(b)) => *b,
        // "auto" or "manual".
        Some(Value::String(_)) => true,
        _ => false,
    };
    Ok((
        sha,
        Info {
            license: license_of(&v),
            gated,
        },
    ))
}

struct RawFile {
    name: String,
    size: u64,
    sha256: String,
}

enum Class {
    /// Not a model file (a readme, an unknown kind of entry).
    Skip,
    Folder,
    /// A `.gguf` with a name this app will not save.
    Odd,
    Split,
    Projector,
    /// No usable checksum or size.
    Unverifiable,
    Ok(RawFile),
}

fn classify(e: &Value) -> Class {
    match e.get("type").and_then(Value::as_str) {
        Some("directory") => return Class::Folder,
        Some("file") => {}
        _ => return Class::Skip,
    }
    let Some(path) = e.get("path").and_then(Value::as_str) else {
        return Class::Skip;
    };
    if !path.to_ascii_lowercase().ends_with(".gguf") {
        return Class::Skip;
    }
    if !name_ok(path) {
        return Class::Odd;
    }
    if is_split(path) {
        return Class::Split;
    }
    if is_projector(path) {
        return Class::Projector;
    }
    let lfs = e.get("lfs");
    let sha = lfs
        .and_then(|l| l.get("oid"))
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .filter(|s| valid_sha256(s));
    let lfs_size = lfs.and_then(|l| l.get("size")).and_then(Value::as_u64);
    let top_size = e.get("size").and_then(Value::as_u64);
    let size = match (lfs_size, top_size) {
        (Some(a), Some(b)) if a != b => None,
        (Some(a), _) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
    .filter(|s| (1..=MAX_FILE_BYTES).contains(s));
    match (sha, size) {
        (Some(sha256), Some(size)) => Class::Ok(RawFile {
            name: path.to_string(),
            size,
            sha256,
        }),
        _ => Class::Unverifiable,
    }
}

async fn fetch_tree(door: &NetDoor, base: &Url, repo: &str, revision: &str) -> Result<Vec<Value>> {
    let url = repo_url(base, repo, &["tree", revision])?;
    match fetch_json(door, &url).await? {
        Value::Array(a) => Ok(a),
        _ => Err(AppError::Network(MSG_BAD_ANSWER.into())),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("{n} {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The `.gguf` files of a repo at its current commit, each with the checksum
/// and size the API states, plus the license and notes about what was left
/// out. Fit badges are added separately by `add_fit`.
pub async fn files(door: &NetDoor, base: &Url, repo: &str) -> Result<HfFiles> {
    if !valid_repo(repo) {
        return Err(AppError::Invalid(MSG_BAD_REPO.into()));
    }
    let (revision, info) = fetch_info(door, base, repo, "main").await?;
    let license_note = license_note(info.license.as_deref());
    let mut out = HfFiles {
        repo: repo.to_string(),
        revision: revision.clone(),
        license: info.license,
        license_note,
        files: Vec::new(),
        notes: Vec::new(),
    };
    if info.gated {
        out.notes.push(MSG_GATED_NOTE.into());
        return Ok(out);
    }
    let tree = fetch_tree(door, base, repo, &revision).await?;
    let (mut folders, mut split, mut projector, mut unchecked) = (0, 0, 0, 0);
    let mut truncated = false;
    for e in tree.iter().take(MAX_TREE_ENTRIES) {
        match classify(e) {
            Class::Skip => {}
            Class::Folder => folders += 1,
            Class::Odd | Class::Unverifiable => unchecked += 1,
            Class::Split => split += 1,
            Class::Projector => projector += 1,
            Class::Ok(f) if out.files.len() < MAX_FILES => out.files.push(HfFile {
                quant: quant_label(&f.name),
                file: f.name,
                size: f.size,
                sha256: f.sha256,
                params_b: None,
                badge: None,
                badge_label: String::new(),
                est_tokens_per_sec: None,
            }),
            Class::Ok(_) => truncated = true,
        }
    }
    if split > 0 {
        out.notes.push(format!(
            "{} left out. This app can only use a model that is a single file.",
            plural(split, "split file was", "split files were")
        ));
    }
    if projector > 0 {
        out.notes.push(format!(
            "{} left out. They are not chat models.",
            plural(
                projector,
                "image helper file was",
                "image helper files were"
            )
        ));
    }
    if unchecked > 0 {
        out.notes.push(format!(
            "{} left out because their details looked wrong or could not be checked.",
            plural(unchecked, "file was", "files were")
        ));
    }
    if folders > 0 {
        out.notes
            .push("Files inside folders of this model are not shown.".into());
    }
    if truncated {
        out.notes
            .push(format!("Only the first {MAX_FILES} files are shown."));
    }
    Ok(out)
}

/// Fills in each file's parameter count and fit badge for this PC. A file
/// whose size cannot be read from its name (or the repo's) gets "Fit unknown".
pub fn add_fit(listing: &mut HfFiles, hw: &HardwareInfo, calibration: Option<Calibration>) {
    for f in &mut listing.files {
        f.params_b = params_for(&f.file, &listing.repo);
        match f.params_b {
            Some(p) => {
                let (badge, speed) =
                    fit::estimate(f.size, fit::FIT_CONTEXT_TOKENS, p, hw, calibration);
                f.badge = Some(badge);
                f.badge_label = badge.label().to_string();
                f.est_tokens_per_sec = speed;
            }
            None => {
                f.badge = None;
                f.badge_label = "Fit unknown".into();
                f.est_tokens_per_sec = None;
            }
        }
    }
}

// -------------------------------------------------------------- download

/// Everything needed to download `file` of `repo` at commit `revision`: the
/// checks above, then the checksum, size and license read from the API for
/// exactly that commit. The address points at that commit, never a branch.
/// Nothing is written; the caller hands the result to the app's downloader.
pub async fn prepare_download(
    store: &Store,
    door: &NetDoor,
    base: &Url,
    model_dir: &Path,
    repo: &str,
    file: &str,
    revision: &str,
) -> Result<CatalogModel> {
    if !valid_repo(repo) {
        return Err(AppError::Invalid(MSG_BAD_REPO.into()));
    }
    if !valid_revision(revision) {
        return Err(AppError::Invalid(MSG_BAD_REVISION.into()));
    }
    check_file_name(file)?;
    if is_split(file) {
        return Err(AppError::Invalid(MSG_SPLIT_FILE.into()));
    }
    check_destination(store, model_dir, file)?;
    let (_, info) = fetch_info(door, base, repo, revision).await?;
    if info.gated {
        return Err(AppError::Invalid(MSG_GATED_DOWNLOAD.into()));
    }
    let tree = fetch_tree(door, base, repo, revision).await?;
    let raw = tree
        .iter()
        .take(MAX_TREE_ENTRIES)
        .filter(|e| e.get("path").and_then(Value::as_str) == Some(file))
        .find_map(|e| match classify(e) {
            Class::Ok(f) => Some(f),
            _ => None,
        })
        .ok_or_else(|| AppError::Invalid(MSG_FILE_GONE.into()))?;
    let (owner, name) = repo
        .split_once('/')
        .ok_or_else(|| AppError::Invalid(MSG_BAD_REPO.into()))?;
    let url = url_with(base, &[owner, name, "resolve", revision, raw.name.as_str()])?;
    Ok(CatalogModel {
        role: CatalogRole::Library,
        id: format!("{HF_ID_PREFIX}{repo}/{}", raw.name),
        name: strip_gguf(&raw.name).to_string(),
        blurb: String::new(),
        repo: repo.to_string(),
        file: raw.name.clone(),
        url,
        sha256: raw.sha256,
        size_bytes: raw.size,
        license: info.license.unwrap_or_else(|| UNKNOWN_LICENSE.into()),
        params_b: params_for(&raw.name, repo).unwrap_or(0.0),
        max_context: 0,
        thinks: true,
        projector: None,
    })
}

/// `hf:owner/name/file.gguf` -> (`owner/name`, `file.gguf`), when both parts
/// are valid.
pub fn parse_id(id: &str) -> Option<(String, String)> {
    let rest = id.strip_prefix(HF_ID_PREFIX)?;
    let mut parts = rest.splitn(3, '/');
    let (owner, name, file) = (parts.next()?, parts.next()?, parts.next()?);
    let repo = format!("{owner}/{name}");
    (valid_repo(&repo) && name_ok(file)).then(|| (repo, file.to_string()))
}

/// Deletes the unfinished `.part` file of a Hugging Face download, if any.
/// A finished file is never touched.
pub fn discard_partial(model_dir: &Path, id: &str) -> Result<()> {
    let (_, file) = parse_id(id).ok_or_else(|| AppError::Invalid(MSG_BAD_ID.into()))?;
    match std::fs::remove_file(model_dir.join(file).with_extension("part")) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
#[path = "hf_tests.rs"]
mod tests;
