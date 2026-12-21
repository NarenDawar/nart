//! Canvases: one working document per conversation, and the replies that
//! rewrote it.
use super::{Store, now_ms};
use crate::chat::canvas::MSG_NOTHING_TO_UNDO;
use crate::error::{AppError, Result};
use crate::store::conversations::{ConversationId, MessageId};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Canvas {
    pub conversation_id: ConversationId,
    pub title: String,
    pub lang: Option<String>,
    pub content: String,
    /// True when Undo has something to bring back (`previous` is set).
    pub can_undo: bool,
    pub open: bool,
    pub updated_at: i64,
}

const SELECT: &str = "SELECT conversation_id, title, lang, content, previous IS NOT NULL, open, updated_at FROM canvases";

fn from_row(r: &Row) -> rusqlite::Result<Canvas> {
    Ok(Canvas {
        conversation_id: ConversationId(r.get(0)?),
        title: r.get(1)?,
        lang: r.get(2)?,
        content: r.get(3)?,
        can_undo: r.get::<_, i64>(4)? != 0,
        open: r.get::<_, i64>(5)? != 0,
        updated_at: r.get(6)?,
    })
}

pub fn get(store: &Store, c: ConversationId) -> Result<Option<Canvas>> {
    Ok(store
        .conn()
        .query_row(
            &format!("{SELECT} WHERE conversation_id = ?1"),
            params![c.0],
            from_row,
        )
        .optional()?)
}

/// Creates or replaces the page's canvas and opens it. An existing canvas's
/// text becomes the Undo text when it differs from `content`.
pub fn open(
    store: &Store,
    c: ConversationId,
    title: &str,
    lang: Option<&str>,
    content: &str,
) -> Result<Canvas> {
    store.conn().execute(
        "INSERT INTO canvases (conversation_id, title, lang, content, previous, open, updated_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 1, ?5)
         ON CONFLICT(conversation_id) DO UPDATE SET
             title = excluded.title,
             lang = excluded.lang,
             previous = CASE WHEN canvases.content <> excluded.content THEN canvases.content ELSE canvases.previous END,
             content = excluded.content,
             open = 1,
             updated_at = excluded.updated_at",
        params![c.0, title, lang, content, now_ms()],
    )?;
    get(store, c)?.ok_or(AppError::NotFound)
}

/// The person's own edits. Undo text is kept.
pub fn save_content(store: &Store, c: ConversationId, content: &str) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE canvases SET content = ?1, updated_at = ?2 WHERE conversation_id = ?3",
        params![content, now_ms(), c.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

pub fn set_open(store: &Store, c: ConversationId, open: bool) -> Result<()> {
    let n = store.conn().execute(
        "UPDATE canvases SET open = ?1, updated_at = ?2 WHERE conversation_id = ?3",
        params![open, now_ms(), c.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Swaps the text and the Undo text (so a second undo redoes).
pub fn undo(store: &Store, c: ConversationId) -> Result<Canvas> {
    {
        let conn = store.conn();
        let previous: Option<Option<String>> = conn
            .query_row(
                "SELECT previous FROM canvases WHERE conversation_id = ?1",
                params![c.0],
                |r| r.get(0),
            )
            .optional()?;
        let previous = previous.ok_or(AppError::NotFound)?;
        if previous.is_none() {
            return Err(AppError::Invalid(MSG_NOTHING_TO_UNDO.into()));
        }
        conn.execute(
            "UPDATE canvases SET content = previous, previous = content, updated_at = ?1 WHERE conversation_id = ?2",
            params![now_ms(), c.0],
        )?;
    }
    get(store, c)?.ok_or(AppError::NotFound)
}

/// A reply rewrote the canvas: previous = content, content = new, and the
/// reply is recorded in `canvas_replies`.
pub fn apply_reply(
    store: &Store,
    c: ConversationId,
    reply: MessageId,
    content: &str,
) -> Result<()> {
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    let n = tx.execute(
        "UPDATE canvases SET previous = content, content = ?1, updated_at = ?2 WHERE conversation_id = ?3",
        params![content, now_ms(), c.0],
    )?;
    if n == 0 {
        return Err(AppError::NotFound);
    }
    tx.execute(
        "INSERT OR IGNORE INTO canvas_replies (message_id) VALUES (?1)",
        params![reply.0],
    )?;
    tx.commit()?;
    Ok(())
}

/// Whether message `id` rewrote its page's canvas.
pub fn is_canvas_reply(store: &Store, id: MessageId) -> Result<bool> {
    let n: i64 = store.conn().query_row(
        "SELECT count(*) FROM canvas_replies WHERE message_id = ?1",
        params![id.0],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::{
        NewMessage, Role, create_conversation, delete_conversation, insert_message,
    };
    use crate::store::testutil::fresh;

    #[test]
    fn open_then_get_returns_the_canvas() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        let cv = open(&s, c, "Draft", Some("rs"), "fn main() {}").unwrap();
        assert_eq!(cv.title, "Draft");
        assert_eq!(cv.lang.as_deref(), Some("rs"));
        assert_eq!(cv.content, "fn main() {}");
        assert!(!cv.can_undo);
        assert!(cv.open);
        assert_eq!(get(&s, c).unwrap(), Some(cv));
    }

    #[test]
    fn opening_over_an_existing_canvas_keeps_it_for_undo() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        open(&s, c, "Draft", None, "old text").unwrap();
        let cv = open(&s, c, "Draft", None, "new text").unwrap();
        assert_eq!(cv.content, "new text");
        assert!(cv.can_undo);
        let undone = undo(&s, c).unwrap();
        assert_eq!(undone.content, "old text");
        let redone = undo(&s, c).unwrap();
        assert_eq!(redone.content, "new text");
    }

    #[test]
    fn undo_with_nothing_to_undo_is_invalid() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        open(&s, c, "Draft", None, "only text").unwrap();
        let err = undo(&s, c).unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_NOTHING_TO_UNDO));
        assert!(matches!(
            undo(&s, ConversationId(999)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn set_open_changes_open() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        open(&s, c, "Draft", None, "text").unwrap();
        set_open(&s, c, false).unwrap();
        assert!(!get(&s, c).unwrap().unwrap().open);
    }

    #[test]
    fn save_content_keeps_undo_text_and_needs_a_canvas() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        open(&s, c, "Draft", None, "old").unwrap();
        open(&s, c, "Draft", None, "new").unwrap();
        save_content(&s, c, "edited").unwrap();
        let cv = get(&s, c).unwrap().unwrap();
        assert_eq!(cv.content, "edited");
        assert!(cv.can_undo);
        assert_eq!(undo(&s, c).unwrap().content, "old");
        assert!(matches!(
            save_content(&s, ConversationId(999), "x"),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn apply_reply_updates_content_and_records_the_reply() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        open(&s, c, "Draft", None, "old").unwrap();
        let m = insert_message(&s, NewMessage::user(c, None, "rewrite")).unwrap();
        let mut reply = NewMessage::user(c, Some(m), "reply");
        reply.role = Role::Assistant;
        let reply = insert_message(&s, reply).unwrap();
        assert!(!is_canvas_reply(&s, reply).unwrap());
        apply_reply(&s, c, reply, "new").unwrap();
        let cv = get(&s, c).unwrap().unwrap();
        assert_eq!(cv.content, "new");
        assert!(cv.can_undo);
        assert!(is_canvas_reply(&s, reply).unwrap());
        assert_eq!(undo(&s, c).unwrap().content, "old");
        assert!(matches!(
            apply_reply(&s, ConversationId(999), reply, "x"),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn deleting_the_conversation_removes_its_canvas() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Page", None, None).unwrap();
        open(&s, c, "Draft", None, "text").unwrap();
        delete_conversation(&s, c).unwrap();
        assert_eq!(get(&s, c).unwrap(), None);
    }
}
