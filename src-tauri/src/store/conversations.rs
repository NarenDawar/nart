use super::projects::ProjectId;
use super::{Store, now_ms};
use crate::error::{AppError, Result};
use crate::tools::ToolUse;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ConversationId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct MessageId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "system" => Ok(Role::System),
            "user" => Ok(Role::User),
            "assistant" => Ok(Role::Assistant),
            other => Err(AppError::Data(format!("unknown role {other}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Complete,
    Streaming,
    Stopped,
    Interrupted,
    Error,
}

impl MessageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MessageStatus::Complete => "complete",
            MessageStatus::Streaming => "streaming",
            MessageStatus::Stopped => "stopped",
            MessageStatus::Interrupted => "interrupted",
            MessageStatus::Error => "error",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "complete" => Ok(MessageStatus::Complete),
            "streaming" => Ok(MessageStatus::Streaming),
            "stopped" => Ok(MessageStatus::Stopped),
            "interrupted" => Ok(MessageStatus::Interrupted),
            "error" => Ok(MessageStatus::Error),
            other => Err(AppError::Data(format!("unknown status {other}"))),
        }
    }
}

/// Serialized in camelCase, like every other type sent to the webview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: MessageId,
    pub conversation_id: ConversationId,
    pub parent_id: Option<MessageId>,
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub model_id: Option<i64>,
    pub token_count: Option<u32>,
    pub created_at: i64,
    /// The raw switch-marker JSON, `None` for an ordinary message. Not sent to
    /// the webview as is; `ThreadMessage` carries it parsed.
    #[serde(skip)]
    pub marker: Option<String>,
    /// The model's thinking before it answered (`None`: it did not think).
    /// Shown apart, never sent back to the model.
    pub reasoning: Option<String>,
    /// How long the thinking took, in milliseconds.
    pub thought_ms: Option<i64>,
    /// Tools the model used while writing this reply, in order.
    pub tool_uses: Vec<ToolUse>,
}

impl Message {
    /// The parsed marker, when this row is a switch marker the app can read.
    pub fn switch_marker(&self) -> Option<SwitchMarker> {
        self.marker
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok())
    }
}

/// Fixed text of a marker row. It is never shown or sent to a model; the
/// interface draws the marker from its data.
pub const MARKER_CONTENT: &str = "The model was switched here.";

/// A note in the page that the engine answering it changed. Stored as JSON in
/// `messages.marker`, for example `{"switch":"model","to":"Qwen3.5 9B","where":"remote"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SwitchMarker {
    /// What was switched: `"model"`, or `"preset"` (then `to` is the preset name).
    pub switch: String,
    /// The display name of the model the page now uses.
    pub to: String,
    /// `"local"` (this computer) or `"remote"` (the remote engine).
    #[serde(rename = "where")]
    pub place: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMessage {
    pub conversation_id: ConversationId,
    pub parent_id: Option<MessageId>,
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub model_id: Option<i64>,
    pub token_count: Option<u32>,
}

impl NewMessage {
    /// A complete user message.
    pub fn user(conversation_id: ConversationId, parent_id: Option<MessageId>, text: &str) -> Self {
        NewMessage {
            conversation_id,
            parent_id,
            role: Role::User,
            content: text.to_string(),
            status: MessageStatus::Complete,
            model_id: None,
            token_count: None,
        }
    }
}

/// A picture attachment after processing: a JPEG scaled to fit the model's
/// per-picture budget, what it costs in tokens, and its size in pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub jpeg: Vec<u8>,
    pub tokens: u32,
    pub width: u32,
    pub height: u32,
}

/// A file to save with a new user message. `picture` is set for pictures,
/// whose `extracted_text` is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
    pub filename: String,
    pub extracted_text: String,
    pub byte_size: u32,
    pub picture: Option<Picture>,
}

/// A file saved with a user message; its text goes to the model with that message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: i64,
    pub message_id: MessageId,
    pub filename: String,
    pub extracted_text: String,
    pub byte_size: u32,
    pub picture: Option<Picture>,
}

/// The size in pixels of a saved picture attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PictureSize {
    pub width: u32,
    pub height: u32,
}

/// What the webview shows of a saved file: its name and size, never its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub id: i64,
    pub filename: String,
    pub byte_size: u32,
    /// Present for a picture attachment.
    pub picture: Option<PictureSize>,
}

impl From<&Attachment> for AttachmentRef {
    fn from(a: &Attachment) -> Self {
        AttachmentRef {
            id: a.id,
            filename: a.filename.clone(),
            byte_size: a.byte_size,
            picture: a.picture.as_ref().map(|p| PictureSize {
                width: p.width,
                height: p.height,
            }),
        }
    }
}

/// An excerpt from the project's folder, sent with a user message. It is a
/// copy, kept with the message so a regenerate sends the same text even after
/// the folder changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub rel_path: String,
    pub start_line: u32,
    pub text: String,
}

/// What the webview shows of a sent excerpt: where it came from, never its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SourceRef {
    pub rel_path: String,
    pub start_line: u32,
}

impl From<&Source> for SourceRef {
    fn from(s: &Source) -> Self {
        SourceRef {
            rel_path: s.rel_path.clone(),
            start_line: s.start_line,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condensation {
    pub id: i64,
    pub conversation_id: ConversationId,
    pub first_message_id: MessageId,
    pub last_message_id: MessageId,
    pub summary: String,
    pub token_count: u32,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewCondensation {
    pub conversation_id: ConversationId,
    pub first_message_id: MessageId,
    pub last_message_id: MessageId,
    pub summary: String,
    pub token_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: ConversationId,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub model_id: Option<i64>,
    pub active_leaf_id: Option<MessageId>,
    pub pinned: bool,
    pub project_id: Option<ProjectId>,
}

const MESSAGE_COLS: &str = "id, conversation_id, parent_id, role, content, status, model_id, token_count, created_at, marker, reasoning, thought_ms, tool_uses";

fn message_from_row(r: &Row) -> rusqlite::Result<Result<Message>> {
    let role: String = r.get(3)?;
    let status: String = r.get(5)?;
    let parent: Option<i64> = r.get(2)?;
    let tokens: Option<i64> = r.get(7)?;
    let tool_uses_json: Option<String> = r.get(12)?;
    let tool_uses: Vec<ToolUse> = tool_uses_json
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let build = || -> Result<Message> {
        Ok(Message {
            id: MessageId(r.get(0)?),
            conversation_id: ConversationId(r.get(1)?),
            parent_id: parent.map(MessageId),
            role: Role::parse(&role)?,
            content: r.get(4)?,
            status: MessageStatus::parse(&status)?,
            model_id: r.get(6)?,
            token_count: tokens.map(|t| t.max(0) as u32),
            created_at: r.get(8)?,
            marker: r.get(9)?,
            reasoning: r.get(10)?,
            thought_ms: r.get(11)?,
            tool_uses,
        })
    };
    Ok(build())
}

pub fn create_conversation(
    store: &Store,
    title: &str,
    model_id: Option<i64>,
    project_id: Option<ProjectId>,
) -> Result<ConversationId> {
    let now = now_ms();
    let conn = store.conn();
    conn.execute(
        "INSERT INTO conversations (title, created_at, updated_at, model_id, project_id) VALUES (?1, ?2, ?2, ?3, ?4)",
        params![title, now, model_id, project_id.map(|p| p.0)],
    )?;
    Ok(ConversationId(conn.last_insert_rowid()))
}

pub fn insert_message(store: &Store, m: NewMessage) -> Result<MessageId> {
    let now = now_ms();
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO messages (conversation_id, parent_id, role, content, status, model_id, token_count, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            m.conversation_id.0,
            m.parent_id.map(|p| p.0),
            m.role.as_str(),
            m.content,
            m.status.as_str(),
            m.model_id,
            m.token_count,
            now
        ],
    )?;
    let id = MessageId(tx.last_insert_rowid());
    tx.execute(
        "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
        params![now, m.conversation_id.0],
    )?;
    tx.commit()?;
    Ok(id)
}

/// Note on the page that its model changed. The marker is a plain message
/// (role `system`, fixed text, `marker` set) added as the child of the active
/// leaf, and it becomes the new active leaf, so the next message continues
/// below it. That keeps the page one path, so `path_to` needs no special case.
///
/// Returns `None` for a page with no messages yet: nothing was said with the
/// old model, so there is nothing to mark.
///
/// Markers are not part of what a model reads (`prompt::is_sendable`), are not
/// indexed for search (the FTS triggers), and never count as a sibling
/// (`tree::siblings`).
pub fn insert_switch_marker(
    store: &Store,
    c: ConversationId,
    marker: &SwitchMarker,
) -> Result<Option<MessageId>> {
    let json = serde_json::to_string(marker)?;
    let now = now_ms();
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    let leaf: Option<i64> = tx
        .query_row(
            "SELECT active_leaf_id FROM conversations WHERE id = ?1",
            params![c.0],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)?;
    let Some(leaf) = leaf else {
        return Ok(None);
    };
    tx.execute(
        "INSERT INTO messages (conversation_id, parent_id, role, content, status, created_at, marker)
         VALUES (?1, ?2, 'system', ?3, 'complete', ?4, ?5)",
        params![c.0, leaf, MARKER_CONTENT, now, json],
    )?;
    let id = MessageId(tx.last_insert_rowid());
    tx.execute(
        "UPDATE conversations SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![id.0, now, c.0],
    )?;
    tx.commit()?;
    Ok(Some(id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    Local,
    Remote,
}

impl ModelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ModelKind::Local => "local",
            ModelKind::Remote => "remote",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        match s {
            "local" => Ok(ModelKind::Local),
            "remote" => Ok(ModelKind::Remote),
            other => Err(AppError::Data(format!("unknown model kind {other}"))),
        }
    }
}

/// Which engine and settings answer a page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineChoice {
    pub model_kind: ModelKind,
    /// The installed model, for a local page.
    pub model_id: Option<i64>,
    /// The remote engine, for a remote page. `None` after that engine is deleted.
    pub remote_engine_id: Option<i64>,
    pub remote_model: Option<String>,
    pub preset_id: Option<i64>,
}

pub fn get_engine_choice(store: &Store, c: ConversationId) -> Result<EngineChoice> {
    let conn = store.conn();
    let row = conn
        .query_row(
            "SELECT model_kind, model_id, remote_engine_id, remote_model, preset_id
             FROM conversations WHERE id = ?1",
            params![c.0],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                ))
            },
        )
        .optional()?;
    let (kind, model_id, remote_engine_id, remote_model, preset_id) =
        row.ok_or(AppError::NotFound)?;
    Ok(EngineChoice {
        model_kind: ModelKind::parse(&kind)?,
        model_id,
        remote_engine_id,
        remote_model,
        preset_id,
    })
}

pub fn set_engine_choice(store: &Store, c: ConversationId, e: &EngineChoice) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE conversations
         SET model_kind = ?1, model_id = ?2, remote_engine_id = ?3, remote_model = ?4, preset_id = ?5
         WHERE id = ?6",
        params![
            e.model_kind.as_str(),
            e.model_id,
            e.remote_engine_id,
            e.remote_model,
            e.preset_id,
            c.0
        ],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Replace a message's text and status. Also bumps the conversation's
/// `updated_at`, so the list order reflects the latest reply or edit.
pub fn update_message_content(
    store: &Store,
    id: MessageId,
    content: &str,
    status: MessageStatus,
) -> Result<()> {
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    let n = tx.execute(
        "UPDATE messages SET content = ?1, status = ?2 WHERE id = ?3",
        params![content, status.as_str(), id.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    tx.execute(
        "UPDATE conversations SET updated_at = ?1
         WHERE id = (SELECT conversation_id FROM messages WHERE id = ?2)",
        params![now_ms(), id.0],
    )?;
    tx.commit()?;
    Ok(())
}

/// Set a reply's thinking and how long it took. An empty `reasoning` clears
/// both. Does not touch the text, the status or the page's `updated_at`.
pub fn update_message_reasoning(
    store: &Store,
    id: MessageId,
    reasoning: &str,
    thought_ms: Option<i64>,
) -> Result<()> {
    let (reasoning, thought_ms) = if reasoning.is_empty() {
        (None, None)
    } else {
        (Some(reasoning), thought_ms)
    };
    let n = store.conn().execute(
        "UPDATE messages SET reasoning = ?1, thought_ms = ?2 WHERE id = ?3",
        params![reasoning, thought_ms, id.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Set a reply's tool uses. An empty slice clears them. Each output is cut to
/// 2,000 characters before saving, so a long file read does not bloat the row.
pub fn update_message_tool_uses(store: &Store, id: MessageId, uses: &[ToolUse]) -> Result<()> {
    let json = if uses.is_empty() {
        None
    } else {
        let mut uses = uses.to_vec();
        for u in &mut uses {
            const MAX_OUTPUT_CHARS: usize = 2_000;
            if u.output.chars().count() > MAX_OUTPUT_CHARS {
                let end = u
                    .output
                    .char_indices()
                    .nth(MAX_OUTPUT_CHARS)
                    .map_or(u.output.len(), |(i, _)| i);
                u.output.truncate(end);
            }
        }
        Some(serde_json::to_string(&uses)?)
    };
    let n = store.conn().execute(
        "UPDATE messages SET tool_uses = ?1 WHERE id = ?2",
        params![json, id.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Insert an optional user message and then an assistant message under it
/// (or under `assistant.parent_id` when there is no user message), and make
/// the assistant message the active leaf. All in one transaction, so a
/// failure never leaves a question without its reply slot.
///
/// With `user` given, `assistant.parent_id` is ignored and set to the new
/// user message. Returns (user id, assistant id).
pub fn insert_exchange(
    store: &Store,
    user: Option<NewMessage>,
    assistant: NewMessage,
) -> Result<(Option<MessageId>, MessageId)> {
    insert_exchange_with(store, user, &[], assistant)
}

/// `insert_exchange` that also saves `attachments` under the new user message,
/// in the same transaction. `attachments` must be empty without a user message.
pub fn insert_exchange_with(
    store: &Store,
    user: Option<NewMessage>,
    attachments: &[NewAttachment],
    mut assistant: NewMessage,
) -> Result<(Option<MessageId>, MessageId)> {
    if user.is_none() && !attachments.is_empty() {
        return Err(AppError::Data(
            "Files can only be saved with a new message.".into(),
        ));
    }
    let now = now_ms();
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    let insert = |m: &NewMessage| -> Result<MessageId> {
        tx.execute(
            "INSERT INTO messages (conversation_id, parent_id, role, content, status, model_id, token_count, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                m.conversation_id.0,
                m.parent_id.map(|p| p.0),
                m.role.as_str(),
                m.content,
                m.status.as_str(),
                m.model_id,
                m.token_count,
                now
            ],
        )?;
        Ok(MessageId(tx.last_insert_rowid()))
    };
    let user_id = match &user {
        Some(u) => {
            if u.conversation_id != assistant.conversation_id {
                return Err(AppError::Data(
                    "The question and its reply must be on the same page.".into(),
                ));
            }
            let id = insert(u)?;
            for a in attachments {
                tx.execute(
                    "INSERT INTO attachments (message_id, filename, extracted_text, byte_size,
                                              image, image_tokens, image_width, image_height)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        id.0,
                        a.filename,
                        a.extracted_text,
                        a.byte_size,
                        a.picture.as_ref().map(|p| &p.jpeg),
                        a.picture.as_ref().map(|p| p.tokens),
                        a.picture.as_ref().map(|p| p.width),
                        a.picture.as_ref().map(|p| p.height),
                    ],
                )?;
            }
            assistant.parent_id = Some(id);
            Some(id)
        }
        None => None,
    };
    let assistant_id = insert(&assistant)?;
    let n = tx.execute(
        "UPDATE conversations SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![assistant_id.0, now, assistant.conversation_id.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit()?;
    Ok((user_id, assistant_id))
}

const ATTACHMENT_COLS: &str = "id, message_id, filename, extracted_text, byte_size,
        image, image_tokens, image_width, image_height";

fn attachment_from_row(r: &Row<'_>) -> rusqlite::Result<Attachment> {
    let size: i64 = r.get(4)?;
    let jpeg: Option<Vec<u8>> = r.get(5)?;
    let picture = match jpeg {
        Some(jpeg) => Some(Picture {
            jpeg,
            tokens: r.get(6)?,
            width: r.get(7)?,
            height: r.get(8)?,
        }),
        None => None,
    };
    Ok(Attachment {
        id: r.get(0)?,
        message_id: MessageId(r.get(1)?),
        filename: r.get(2)?,
        extracted_text: r.get(3)?,
        byte_size: size.clamp(0, u32::MAX as i64) as u32,
        picture,
    })
}

/// The files saved with message `id`, in the order they were attached.
pub fn attachments_for(store: &Store, id: MessageId) -> Result<Vec<Attachment>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!(
        "SELECT {ATTACHMENT_COLS} FROM attachments WHERE message_id = ?1 ORDER BY id"
    ))?;
    let rows = stmt.query_map(params![id.0], attachment_from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The saved file with row id `id`.
pub fn attachment_by_id(store: &Store, id: i64) -> Result<Attachment> {
    let conn = store.conn();
    let row = conn
        .query_row(
            &format!("SELECT {ATTACHMENT_COLS} FROM attachments WHERE id = ?1"),
            params![id],
            attachment_from_row,
        )
        .optional()?;
    row.ok_or(AppError::NotFound)
}

/// Replaces every excerpt saved for `message` with `sources`, in `ord` order,
/// in one transaction so a regenerate never sees a half-written set.
pub fn save_sources(store: &Store, message: MessageId, sources: &[Source]) -> Result<()> {
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM message_sources WHERE message_id = ?1",
        params![message.0],
    )?;
    for (ord, s) in sources.iter().enumerate() {
        tx.execute(
            "INSERT INTO message_sources (message_id, ord, rel_path, start_line, text)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                message.0,
                ord as i64,
                s.rel_path,
                s.start_line as i64,
                s.text
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// The excerpts sent with `message`, in `ord` order.
pub fn sources_of(store: &Store, message: MessageId) -> Result<Vec<Source>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT rel_path, start_line, text FROM message_sources
          WHERE message_id = ?1 ORDER BY ord",
    )?;
    let rows = stmt.query_map(params![message.0], |r| {
        Ok(Source {
            rel_path: r.get(0)?,
            start_line: r.get::<_, i64>(1)?.max(0) as u32,
            text: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get_message(store: &Store, id: MessageId) -> Result<Message> {
    let conn = store.conn();
    let row = conn
        .query_row(
            &format!("SELECT {MESSAGE_COLS} FROM messages WHERE id = ?1"),
            params![id.0],
            message_from_row,
        )
        .optional()?;
    row.ok_or(AppError::NotFound)?
}

pub fn children(store: &Store, id: MessageId) -> Result<Vec<Message>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!(
        "SELECT {MESSAGE_COLS} FROM messages WHERE parent_id = ?1 ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map(params![id.0], message_from_row)?;
    rows.map(|r| r?).collect()
}

/// Every message of a conversation, on every branch, oldest first.
pub fn all_messages(store: &Store, c: ConversationId) -> Result<Vec<Message>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!(
        "SELECT {MESSAGE_COLS} FROM messages WHERE conversation_id = ?1 ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map(params![c.0], message_from_row)?;
    rows.map(|r| r?).collect()
}

/// The messages of a conversation that have no parent (the first message and
/// any edits of it), oldest first.
pub fn root_messages(store: &Store, c: ConversationId) -> Result<Vec<Message>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(&format!(
        "SELECT {MESSAGE_COLS} FROM messages WHERE conversation_id = ?1 AND parent_id IS NULL ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map(params![c.0], message_from_row)?;
    rows.map(|r| r?).collect()
}

/// Point a conversation at a leaf message. The message must belong to that
/// conversation.
pub fn set_active_leaf(store: &Store, c: ConversationId, leaf: MessageId) -> Result<()> {
    let owner = get_message(store, leaf)?.conversation_id;
    if owner != c {
        return Err(AppError::Data(
            "That message is on a different page.".into(),
        ));
    }
    let n = store.conn().execute(
        "UPDATE conversations SET active_leaf_id = ?1 WHERE id = ?2",
        params![leaf.0, c.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Turn a user's search text into a safe FTS5 query: every word is quoted and
/// matched as a prefix, all words must match.
fn fts_query(search: &str) -> Option<String> {
    let parts: Vec<String> = search
        .split_whitespace()
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

pub fn list_conversations(store: &Store, search: Option<&str>) -> Result<Vec<ConversationSummary>> {
    let conn = store.conn();
    let map = |r: &Row| -> rusqlite::Result<ConversationSummary> {
        Ok(ConversationSummary {
            id: ConversationId(r.get(0)?),
            title: r.get(1)?,
            created_at: r.get(2)?,
            updated_at: r.get(3)?,
            model_id: r.get(4)?,
            active_leaf_id: r.get::<_, Option<i64>>(5)?.map(MessageId),
            pinned: r.get::<_, i64>(6)? != 0,
            project_id: r.get::<_, Option<i64>>(7)?.map(ProjectId),
        })
    };
    let cols = "id, title, created_at, updated_at, model_id, active_leaf_id, pinned, project_id";
    let order = "ORDER BY pinned DESC, updated_at DESC, id DESC";
    let out = match search.and_then(fts_query) {
        None => {
            let mut stmt = conn.prepare(&format!("SELECT {cols} FROM conversations {order}"))?;
            stmt.query_map([], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
        Some(q) => {
            let mut stmt = conn.prepare(&format!(
                "SELECT {cols} FROM conversations
                 WHERE id IN (SELECT m.conversation_id FROM messages m
                              WHERE m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?1))
                    OR instr(lower(title), lower(?2)) > 0
                 {order}"
            ))?;
            stmt.query_map(params![q, search.unwrap_or("").trim()], map)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        }
    };
    Ok(out)
}

/// One conversation's summary row.
pub fn get_conversation(store: &Store, id: ConversationId) -> Result<ConversationSummary> {
    let conn = store.conn();
    conn.query_row(
        "SELECT id, title, created_at, updated_at, model_id, active_leaf_id, pinned, project_id
         FROM conversations WHERE id = ?1",
        params![id.0],
        |r| {
            Ok(ConversationSummary {
                id: ConversationId(r.get(0)?),
                title: r.get(1)?,
                created_at: r.get(2)?,
                updated_at: r.get(3)?,
                model_id: r.get(4)?,
                active_leaf_id: r.get::<_, Option<i64>>(5)?.map(MessageId),
                pinned: r.get::<_, i64>(6)? != 0,
                project_id: r.get::<_, Option<i64>>(7)?.map(ProjectId),
            })
        },
    )
    .optional()?
    .ok_or(AppError::NotFound)
}

/// Put a page in a project, or take it out with `None`.
pub fn set_project(store: &Store, id: ConversationId, project: Option<ProjectId>) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
        params![project.map(|p| p.0), id.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// The project a page belongs to, if any.
pub fn project_of(store: &Store, id: ConversationId) -> Result<Option<ProjectId>> {
    store
        .conn()
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            params![id.0],
            |r| r.get::<_, Option<i64>>(0),
        )
        .optional()?
        .ok_or(AppError::NotFound)
        .map(|p| p.map(ProjectId))
}

pub fn rename_conversation(store: &Store, id: ConversationId, title: &str) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE conversations SET title = ?1 WHERE id = ?2",
        params![title, id.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Delete a conversation with its messages, attachments, condensations and search rows.
pub fn delete_conversation(store: &Store, id: ConversationId) -> Result<()> {
    store
        .conn()
        .execute("DELETE FROM conversations WHERE id = ?1", params![id.0])?;
    Ok(())
}

pub fn insert_condensation(store: &Store, c: NewCondensation) -> Result<i64> {
    let conn = store.conn();
    conn.execute(
        "INSERT INTO condensations (conversation_id, first_message_id, last_message_id, summary, token_count, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            c.conversation_id.0,
            c.first_message_id.0,
            c.last_message_id.0,
            c.summary,
            c.token_count,
            now_ms()
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn condensations_for(store: &Store, c: ConversationId) -> Result<Vec<Condensation>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT id, conversation_id, first_message_id, last_message_id, summary, token_count, created_at
         FROM condensations WHERE conversation_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map(params![c.0], |r| {
        Ok(Condensation {
            id: r.get(0)?,
            conversation_id: ConversationId(r.get(1)?),
            first_message_id: MessageId(r.get(2)?),
            last_message_id: MessageId(r.get(3)?),
            summary: r.get(4)?,
            token_count: r.get::<_, i64>(5)?.max(0) as u32,
            created_at: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn search_finds_message_text() {
        let (_d, _k, s) = fresh();
        let a = create_conversation(&s, "Bread", None, None).unwrap();
        insert_message(
            &s,
            NewMessage::user(a, None, "how do I feed my sourdough starter"),
        )
        .unwrap();
        let b = create_conversation(&s, "Other", None, None).unwrap();
        insert_message(&s, NewMessage::user(b, None, "tell me about rust")).unwrap();
        let found = list_conversations(&s, Some("sourdough")).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, a);
        // prefix, title match and hostile input
        assert_eq!(list_conversations(&s, Some("sour")).unwrap().len(), 1);
        assert_eq!(list_conversations(&s, Some("OTHER")).unwrap().len(), 1);
        assert!(list_conversations(&s, Some("\"( AND *")).is_ok());
        assert_eq!(list_conversations(&s, None).unwrap().len(), 2);
        assert_eq!(list_conversations(&s, Some("  ")).unwrap().len(), 2);
    }

    #[test]
    fn a_reply_keeps_its_thinking_and_how_long_it_took() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        let fresh_msg = get_message(&s, m).unwrap();
        assert_eq!(fresh_msg.reasoning, None);
        assert_eq!(fresh_msg.thought_ms, None);
        update_message_reasoning(&s, m, "hmm", Some(1200)).unwrap();
        let got = get_message(&s, m).unwrap();
        assert_eq!(got.reasoning.as_deref(), Some("hmm"));
        assert_eq!(got.thought_ms, Some(1200));
        // Thinking is not searchable page text.
        assert!(list_conversations(&s, Some("hmm")).unwrap().is_empty());
        update_message_reasoning(&s, m, "", None).unwrap();
        let cleared = get_message(&s, m).unwrap();
        assert_eq!(cleared.reasoning, None);
        assert_eq!(cleared.thought_ms, None);
        assert!(matches!(
            update_message_reasoning(&s, MessageId(9999), "x", None),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn edited_message_text_is_searchable_and_old_text_is_not() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "alpha")).unwrap();
        update_message_content(&s, m, "bravo", MessageStatus::Complete).unwrap();
        assert!(list_conversations(&s, Some("alpha")).unwrap().is_empty());
        assert_eq!(list_conversations(&s, Some("bravo")).unwrap().len(), 1);
    }

    #[test]
    fn delete_conversation_removes_messages_and_fts_rows() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "gone", None, None).unwrap();
        let m1 = insert_message(&s, NewMessage::user(c, None, "one")).unwrap();
        let m2 = insert_message(&s, NewMessage::user(c, Some(m1), "two")).unwrap();
        insert_condensation(
            &s,
            NewCondensation {
                conversation_id: c,
                first_message_id: m1,
                last_message_id: m2,
                summary: "sum".into(),
                token_count: 3,
            },
        )
        .unwrap();
        let keep = create_conversation(&s, "keep", None, None).unwrap();
        insert_message(&s, NewMessage::user(keep, None, "stay")).unwrap();

        delete_conversation(&s, c).unwrap();
        assert_eq!(count(&s, "SELECT count(*) FROM messages"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM messages_fts"), 1);
        assert_eq!(count(&s, "SELECT count(*) FROM condensations"), 0);
        assert_eq!(list_conversations(&s, None).unwrap().len(), 1);
    }

    #[test]
    fn branches_children_and_active_leaf() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", Some(7), None).unwrap();
        let root = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        let mut a = NewMessage::user(c, Some(root), "a1");
        a.role = Role::Assistant;
        let a1 = insert_message(&s, a.clone()).unwrap();
        a.content = "a2".into();
        let a2 = insert_message(&s, a).unwrap();
        let kids = children(&s, root).unwrap();
        assert_eq!(kids.iter().map(|m| m.id).collect::<Vec<_>>(), vec![a1, a2]);
        assert_eq!(kids[0].role, Role::Assistant);
        set_active_leaf(&s, c, a2).unwrap();
        let sum = &list_conversations(&s, None).unwrap()[0];
        assert_eq!(sum.active_leaf_id, Some(a2));
        assert_eq!(sum.model_id, Some(7));
        assert!(matches!(
            get_message(&s, MessageId(999)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn set_active_leaf_rejects_message_from_another_conversation() {
        let (_d, _k, s) = fresh();
        let a = create_conversation(&s, "a", None, None).unwrap();
        let b = create_conversation(&s, "b", None, None).unwrap();
        let ma = insert_message(&s, NewMessage::user(a, None, "x")).unwrap();
        let mb = insert_message(&s, NewMessage::user(b, None, "y")).unwrap();
        assert!(matches!(set_active_leaf(&s, a, mb), Err(AppError::Data(_))));
        set_active_leaf(&s, a, ma).unwrap();
        assert!(matches!(
            set_active_leaf(&s, a, MessageId(999)),
            Err(AppError::NotFound)
        ));
        let list = list_conversations(&s, None).unwrap();
        assert_eq!(
            list.iter().find(|c| c.id == b).unwrap().active_leaf_id,
            None
        );
    }

    #[test]
    fn content_update_bumps_conversation_updated_at() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        s.conn()
            .execute("UPDATE conversations SET updated_at = 1", [])
            .unwrap();
        update_message_content(&s, m, "q2", MessageStatus::Complete).unwrap();
        assert!(get_conversation(&s, c).unwrap().updated_at > 1);
        assert!(matches!(
            get_conversation(&s, ConversationId(99)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn insert_exchange_adds_both_and_sets_leaf() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let mut a = NewMessage::user(c, None, "");
        a.role = Role::Assistant;
        a.status = MessageStatus::Streaming;
        let (u, aid) =
            insert_exchange(&s, Some(NewMessage::user(c, None, "q")), a.clone()).unwrap();
        let u = u.unwrap();
        assert_eq!(get_message(&s, aid).unwrap().parent_id, Some(u));
        assert_eq!(get_conversation(&s, c).unwrap().active_leaf_id, Some(aid));
        // a reply slot alone (regenerate)
        a.parent_id = Some(u);
        let (none, a2) = insert_exchange(&s, None, a).unwrap();
        assert!(none.is_none());
        assert_eq!(children(&s, u).unwrap().len(), 2);
        assert_eq!(get_conversation(&s, c).unwrap().active_leaf_id, Some(a2));
    }

    #[test]
    fn root_messages_lists_parentless_only() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let r1 = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        insert_message(&s, NewMessage::user(c, Some(r1), "a")).unwrap();
        let r2 = insert_message(&s, NewMessage::user(c, None, "q edited")).unwrap();
        let ids: Vec<_> = root_messages(&s, c).unwrap().iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![r1, r2]);
    }

    #[test]
    fn sources_round_trip_replace_and_cascade() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        assert!(sources_of(&s, m).unwrap().is_empty());
        let first = vec![
            Source {
                rel_path: "a.txt".into(),
                start_line: 3,
                text: "alpha".into(),
            },
            Source {
                rel_path: "b.txt".into(),
                start_line: 9,
                text: "beta".into(),
            },
        ];
        save_sources(&s, m, &first).unwrap();
        assert_eq!(sources_of(&s, m).unwrap(), first);
        // Replacing removes the earlier rows.
        let second = vec![Source {
            rel_path: "c.txt".into(),
            start_line: 1,
            text: "gamma".into(),
        }];
        save_sources(&s, m, &second).unwrap();
        assert_eq!(sources_of(&s, m).unwrap(), second);
        // Deleting the page takes its excerpts with it.
        delete_conversation(&s, c).unwrap();
        let n: i64 = s
            .conn()
            .query_row("SELECT count(*) FROM message_sources", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn tool_uses_round_trip_and_a_long_output_is_cut() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        assert!(get_message(&s, m).unwrap().tool_uses.is_empty());
        let long = "é".repeat(2_500);
        let uses = vec![
            ToolUse {
                name: "calculate".into(),
                label: "Calculated 6*7".into(),
                output: "42".into(),
                ok: true,
            },
            ToolUse {
                name: "read_folder_file".into(),
                label: "Read a.txt".into(),
                output: long,
                ok: false,
            },
        ];
        update_message_tool_uses(&s, m, &uses).unwrap();
        let got = get_message(&s, m).unwrap().tool_uses;
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], uses[0]);
        assert_eq!(got[1].name, "read_folder_file");
        assert!(!got[1].ok);
        assert_eq!(got[1].output.chars().count(), 2_000);
        assert_eq!(got[1].output, "é".repeat(2_000));
        update_message_tool_uses(&s, m, &[]).unwrap();
        assert!(get_message(&s, m).unwrap().tool_uses.is_empty());
        assert_eq!(
            count(&s, "SELECT count(*) FROM messages WHERE tool_uses IS NULL"),
            1
        );
        assert!(matches!(
            update_message_tool_uses(&s, MessageId(9999), &[]),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn rename_and_condensations_round_trip() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "old", None, None).unwrap();
        rename_conversation(&s, c, "new").unwrap();
        assert_eq!(list_conversations(&s, None).unwrap()[0].title, "new");
        assert!(matches!(
            rename_conversation(&s, ConversationId(99), "x"),
            Err(AppError::NotFound)
        ));
        let m = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        let id = insert_condensation(
            &s,
            NewCondensation {
                conversation_id: c,
                first_message_id: m,
                last_message_id: m,
                summary: "s".into(),
                token_count: 5,
            },
        )
        .unwrap();
        let got = condensations_for(&s, c).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, id);
        assert_eq!(got[0].token_count, 5);
    }
}
