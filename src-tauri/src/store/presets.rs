//! Presets: a named bundle of a system prompt and sampling values. Three are
//! built in (Balanced, Precise, Creative); people can add their own.
//!
//! A page names its preset in `conversations.preset_id`. A page whose id is
//! empty, or points at a preset that no longer exists, uses Balanced, with no
//! marker (nothing was switched). A NULL sampling value means "use the
//! engine's default".

use super::{Store, now_ms};
use crate::chat::memory::RESERVED_FOR_REPLY;
use crate::error::{AppError, Result};
use crate::store::conversations::ConversationId;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct PresetId(pub i64);

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Preset {
    pub id: PresetId,
    pub name: String,
    pub builtin: bool,
    pub system_prompt: String,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
    /// Longest reply, or none to let the page's free room decide.
    pub max_tokens: Option<u32>,
    /// Context size wanted, or none. It only takes effect when the engine
    /// next starts.
    pub context_size: Option<u32>,
}

/// What a person can set. `id` empty creates a preset; set, it updates one.
/// Each sampling value left empty means the engine's default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PresetInput {
    pub id: Option<PresetId>,
    pub name: String,
    pub system_prompt: String,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
    pub max_tokens: Option<u32>,
    pub context_size: Option<u32>,
}

pub const MAX_NAME_CHARS: usize = 60;
pub const MAX_PROMPT_CHARS: usize = 8000;
pub const MIN_MAX_TOKENS: u32 = 16;
/// The most a preset may ask for in one reply: the reply reserve.
pub const MAX_MAX_TOKENS: u32 = RESERVED_FOR_REPLY;
pub const MIN_CONTEXT: u32 = 512;
pub const MAX_CONTEXT: u32 = 131072;

pub const MSG_BUILTIN: &str = "Built-in presets can't be changed. Duplicate it to make your own.";
pub const MSG_NAME_TAKEN: &str = "A preset with that name already exists. Pick another name.";
pub const MSG_NAME_LENGTH: &str = "A preset name needs 1 to 60 characters.";
pub const MSG_PROMPT_LENGTH: &str =
    "The system prompt is too long. Keep it under 8,000 characters.";

fn out_of_range(what: &str, lo: &str, hi: &str) -> AppError {
    AppError::Invalid(format!(
        "{what} must be between {lo} and {hi}. Change it and try again."
    ))
}

fn check_f32(what: &str, v: Option<f32>, lo: f32, hi: f32) -> Result<()> {
    match v {
        Some(x) if !(lo..=hi).contains(&x) => {
            Err(out_of_range(what, &lo.to_string(), &hi.to_string()))
        }
        _ => Ok(()),
    }
}

fn check_u32(what: &str, v: Option<u32>, lo: u32, hi: u32) -> Result<()> {
    match v {
        Some(x) if !(lo..=hi).contains(&x) => {
            Err(out_of_range(what, &lo.to_string(), &hi.to_string()))
        }
        _ => Ok(()),
    }
}

/// The input with the name trimmed, or the first reason it is refused.
pub fn validate(p: &PresetInput) -> Result<PresetInput> {
    let name = p.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(AppError::Invalid(MSG_NAME_LENGTH.into()));
    }
    if p.system_prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(AppError::Invalid(MSG_PROMPT_LENGTH.into()));
    }
    check_f32("Temperature", p.temperature, 0.0, 2.0)?;
    check_f32("Top P", p.top_p, 0.0, 1.0)?;
    check_u32("Top K", p.top_k, 0, 200)?;
    check_f32("Min P", p.min_p, 0.0, 1.0)?;
    check_f32("Repeat penalty", p.repeat_penalty, 1.0, 2.0)?;
    check_u32("Reply length", p.max_tokens, MIN_MAX_TOKENS, MAX_MAX_TOKENS)?;
    check_u32("Context size", p.context_size, MIN_CONTEXT, MAX_CONTEXT)?;
    Ok(PresetInput {
        name: name.to_string(),
        ..p.clone()
    })
}

const COLUMNS: &str = "id, name, builtin, system_prompt, temperature, top_p, top_k, min_p, \
                       repeat_penalty, max_tokens, context_size";

fn from_row(r: &Row<'_>) -> rusqlite::Result<Preset> {
    let f = |i: usize| -> rusqlite::Result<Option<f32>> {
        Ok(r.get::<_, Option<f64>>(i)?.map(|v| v as f32))
    };
    Ok(Preset {
        id: PresetId(r.get(0)?),
        name: r.get(1)?,
        builtin: r.get::<_, i64>(2)? != 0,
        system_prompt: r.get(3)?,
        temperature: f(4)?,
        top_p: f(5)?,
        top_k: r.get(6)?,
        min_p: f(7)?,
        repeat_penalty: f(8)?,
        max_tokens: r.get(9)?,
        context_size: r.get(10)?,
    })
}

pub fn list(store: &Store) -> Result<Vec<Preset>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM presets ORDER BY builtin DESC, id"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(store: &Store, id: PresetId) -> Result<Preset> {
    store
        .conn()
        .query_row(
            &format!("SELECT {COLUMNS} FROM presets WHERE id = ?1"),
            params![id.0],
            from_row,
        )
        .optional()?
        .ok_or(AppError::NotFound)
}

/// Balanced: the preset a new page, or a page whose preset is gone, uses.
/// Should even that row be missing, a plain preset built from the app's own
/// constants stands in, so a reply never fails over it.
pub fn default_preset(store: &Store) -> Result<Preset> {
    let found = store
        .conn()
        .query_row(
            &format!("SELECT {COLUMNS} FROM presets WHERE builtin = 1 AND name = 'Balanced'"),
            [],
            from_row,
        )
        .optional()?;
    Ok(found.unwrap_or_else(|| Preset {
        id: PresetId(0),
        name: "Balanced".into(),
        builtin: true,
        system_prompt: crate::chat::service::DEFAULT_SYSTEM_PROMPT.into(),
        temperature: Some(crate::chat::service::REPLY_TEMPERATURE),
        top_p: Some(crate::chat::service::REPLY_TOP_P),
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        max_tokens: None,
        context_size: None,
    }))
}

/// The preset a page uses: its own, else Balanced. `None` is a page not
/// created yet.
pub fn for_page(store: &Store, c: Option<ConversationId>) -> Result<Preset> {
    let id: Option<i64> = match c {
        Some(c) => store
            .conn()
            .query_row(
                "SELECT preset_id FROM conversations WHERE id = ?1",
                params![c.0],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(AppError::NotFound)?,
        None => None,
    };
    match id {
        Some(id) => match get(store, PresetId(id)) {
            Ok(p) => Ok(p),
            Err(AppError::NotFound) => default_preset(store),
            Err(e) => Err(e),
        },
        None => default_preset(store),
    }
}

/// How many pages name this preset (an empty id is not counted).
pub fn pages_using(store: &Store, id: PresetId) -> Result<i64> {
    Ok(store.conn().query_row(
        "SELECT count(*) FROM conversations WHERE preset_id = ?1",
        params![id.0],
        |r| r.get(0),
    )?)
}

fn name_taken(e: rusqlite::Error) -> AppError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            AppError::Invalid(MSG_NAME_TAKEN.into())
        }
        _ => e.into(),
    }
}

/// Creates a preset (`id` empty) or updates a custom one. Nothing is saved
/// when any value is refused.
pub fn save(store: &Store, input: &PresetInput) -> Result<Preset> {
    let p = validate(input)?;
    let now = now_ms();
    let id = {
        let conn = store.conn();
        match p.id {
            None => {
                conn.execute(
                    "INSERT INTO presets
                     (name, builtin, system_prompt, temperature, top_p, top_k, min_p,
                      repeat_penalty, max_tokens, context_size, created_at, updated_at)
                     VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![
                        p.name,
                        p.system_prompt,
                        p.temperature,
                        p.top_p,
                        p.top_k,
                        p.min_p,
                        p.repeat_penalty,
                        p.max_tokens,
                        p.context_size,
                        now
                    ],
                )
                .map_err(name_taken)?;
                conn.last_insert_rowid()
            }
            Some(id) => {
                let builtin: Option<i64> = conn
                    .query_row(
                        "SELECT builtin FROM presets WHERE id = ?1",
                        params![id.0],
                        |r| r.get(0),
                    )
                    .optional()?;
                match builtin {
                    None => return Err(AppError::NotFound),
                    Some(b) if b != 0 => return Err(AppError::Invalid(MSG_BUILTIN.into())),
                    Some(_) => {}
                }
                conn.execute(
                    "UPDATE presets SET name = ?1, system_prompt = ?2, temperature = ?3,
                     top_p = ?4, top_k = ?5, min_p = ?6, repeat_penalty = ?7,
                     max_tokens = ?8, context_size = ?9, updated_at = ?10
                     WHERE id = ?11",
                    params![
                        p.name,
                        p.system_prompt,
                        p.temperature,
                        p.top_p,
                        p.top_k,
                        p.min_p,
                        p.repeat_penalty,
                        p.max_tokens,
                        p.context_size,
                        now,
                        id.0
                    ],
                )
                .map_err(name_taken)?;
                id.0
            }
        }
    };
    get(store, PresetId(id))
}

fn input_of(p: &Preset, name: String) -> PresetInput {
    PresetInput {
        id: None,
        name,
        system_prompt: p.system_prompt.clone(),
        temperature: p.temperature,
        top_p: p.top_p,
        top_k: p.top_k,
        min_p: p.min_p,
        repeat_penalty: p.repeat_penalty,
        max_tokens: p.max_tokens,
        context_size: p.context_size,
    }
}

/// `base`, or `base (2)`, `base (3)`... cut to fit the name limit: the first
/// name nobody uses.
pub fn free_name(store: &Store, base: &str) -> Result<String> {
    let taken = |n: &str| -> Result<bool> {
        Ok(store.conn().query_row(
            "SELECT count(*) FROM presets WHERE name = ?1",
            params![n],
            |r| r.get::<_, i64>(0),
        )? > 0)
    };
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let room = MAX_NAME_CHARS - suffix.chars().count();
        let cut: String = base.chars().take(room).collect();
        let name = format!("{}{suffix}", cut.trim_end());
        if !taken(&name)? {
            return Ok(name);
        }
        n += 1;
    }
}

/// A custom copy of any preset, named "NAME copy".
pub fn duplicate(store: &Store, id: PresetId) -> Result<Preset> {
    let src = get(store, id)?;
    let name = free_name(store, &format!("{} copy", src.name))?;
    save(store, &input_of(&src, name))
}

/// Adds a preset read from a file. A name already in use gets "(2)" and so on.
pub fn add_imported(store: &Store, input: &PresetInput) -> Result<Preset> {
    let mut p = validate(input)?;
    p.id = None;
    p.name = free_name(store, &p.name)?;
    save(store, &p)
}

pub fn msg_in_use(n: i64) -> String {
    if n == 1 {
        "One page uses this preset. Switch that page to another preset, then delete this one."
            .into()
    } else {
        format!(
            "{n} pages use this preset. Switch those pages to another preset, then delete this one."
        )
    }
}

/// Deletes a custom preset that no page uses.
pub fn delete(store: &Store, id: PresetId) -> Result<()> {
    let p = get(store, id)?;
    if p.builtin {
        return Err(AppError::Invalid(MSG_BUILTIN.into()));
    }
    let n = pages_using(store, id)?;
    if n > 0 {
        return Err(AppError::Invalid(msg_in_use(n)));
    }
    store
        .conn()
        .execute("DELETE FROM presets WHERE id = ?1", params![id.0])?;
    Ok(())
}

/// The preset of the page changed most recently, or Balanced with no pages.
/// The engine starts with this one's context size.
pub fn latest_page_preset(store: &Store) -> Result<Preset> {
    let c: Option<i64> = store
        .conn()
        .query_row(
            "SELECT id FROM conversations ORDER BY updated_at DESC, id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    for_page(store, c.map(ConversationId))
}
