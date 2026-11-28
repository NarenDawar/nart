use super::{Store, now_ms};
use crate::error::{AppError, Result};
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

/// A file to save with a new user message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
    pub filename: String,
    pub extracted_text: String,
    pub byte_size: u32,
}

/// A file saved with a user message; its text goes to the model with that message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: i64,
    pub message_id: MessageId,
    pub filename: String,
    pub extracted_text: String,
    pub byte_size: u32,
}

/// What the webview shows of a saved file: its name and size, never its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRef {
    pub id: i64,
    pub filename: String,
    pub byte_size: u32,
}

impl From<&Attachment> for AttachmentRef {
    fn from(a: &Attachment) -> Self {
        AttachmentRef {
            id: a.id,
            filename: a.filename.clone(),
            byte_size: a.byte_size,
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
}

const MESSAGE_COLS: &str =
    "id, conversation_id, parent_id, role, content, status, model_id, token_count, created_at";

fn message_from_row(r: &Row) -> rusqlite::Result<Result<Message>> {
    let role: String = r.get(3)?;
    let status: String = r.get(5)?;
    let parent: Option<i64> = r.get(2)?;
    let tokens: Option<i64> = r.get(7)?;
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
        })
    };
    Ok(build())
}

pub fn create_conversation(
    store: &Store,
    title: &str,
    model_id: Option<i64>,
) -> Result<ConversationId> {
    let now = now_ms();
    let conn = store.conn();
    conn.execute(
        "INSERT INTO conversations (title, created_at, updated_at, model_id) VALUES (?1, ?2, ?2, ?3)",
        params![title, now, model_id],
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
                    "INSERT INTO attachments (message_id, filename, extracted_text, byte_size)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![id.0, a.filename, a.extracted_text, a.byte_size],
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

/// The files saved with message `id`, in the order they were attached.
pub fn attachments_for(store: &Store, id: MessageId) -> Result<Vec<Attachment>> {
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT id, message_id, filename, extracted_text, byte_size
         FROM attachments WHERE message_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map(params![id.0], |r| {
        let size: i64 = r.get(4)?;
        Ok(Attachment {
            id: r.get(0)?,
            message_id: MessageId(r.get(1)?),
            filename: r.get(2)?,
            extracted_text: r.get(3)?,
            byte_size: size.clamp(0, u32::MAX as i64) as u32,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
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
        })
    };
    let cols = "id, title, created_at, updated_at, model_id, active_leaf_id, pinned";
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
        "SELECT id, title, created_at, updated_at, model_id, active_leaf_id, pinned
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
            })
        },
    )
    .optional()?
    .ok_or(AppError::NotFound)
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
        let a = create_conversation(&s, "Bread", None).unwrap();
        insert_message(
            &s,
            NewMessage::user(a, None, "how do I feed my sourdough starter"),
        )
        .unwrap();
        let b = create_conversation(&s, "Other", None).unwrap();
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
    fn edited_message_text_is_searchable_and_old_text_is_not() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None).unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "alpha")).unwrap();
        update_message_content(&s, m, "bravo", MessageStatus::Complete).unwrap();
        assert!(list_conversations(&s, Some("alpha")).unwrap().is_empty());
        assert_eq!(list_conversations(&s, Some("bravo")).unwrap().len(), 1);
    }

    #[test]
    fn delete_conversation_removes_messages_and_fts_rows() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "gone", None).unwrap();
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
        let keep = create_conversation(&s, "keep", None).unwrap();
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
        let c = create_conversation(&s, "t", Some(7)).unwrap();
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
        let a = create_conversation(&s, "a", None).unwrap();
        let b = create_conversation(&s, "b", None).unwrap();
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
        let c = create_conversation(&s, "t", None).unwrap();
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
        let c = create_conversation(&s, "t", None).unwrap();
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
        let c = create_conversation(&s, "t", None).unwrap();
        let r1 = insert_message(&s, NewMessage::user(c, None, "q")).unwrap();
        insert_message(&s, NewMessage::user(c, Some(r1), "a")).unwrap();
        let r2 = insert_message(&s, NewMessage::user(c, None, "q edited")).unwrap();
        let ids: Vec<_> = root_messages(&s, c).unwrap().iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![r1, r2]);
    }

    #[test]
    fn rename_and_condensations_round_trip() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "old", None).unwrap();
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
