//! The page list: list (with search), rename and delete.
//!
//! The SQL lives in `store::conversations`; these functions add the checks a
//! user-facing command needs (empty names, a reply still being written).

use crate::AppState;
use crate::chat::service::ActiveStreams;
use crate::engine::router::{self, ModelRef, PageModel};
use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::conversations::{self, ConversationId, ConversationSummary};
use tauri::State;

/// Longest page name kept; longer names are cut at a character boundary.
pub const MAX_TITLE_CHARS: usize = 120;
pub const MSG_EMPTY_TITLE: &str = "Give the page a name first.";

/// Every page, newest first. With `search`, only pages whose name or text
/// contains every word (as a word prefix).
pub fn list(store: &Store, search: Option<&str>) -> Result<Vec<ConversationSummary>> {
    let search = search.map(str::trim).filter(|s| !s.is_empty());
    conversations::list_conversations(store, search)
}

/// Renames a page. Returns the name as saved (trimmed, at most `MAX_TITLE_CHARS`).
pub fn rename(store: &Store, id: ConversationId, title: &str) -> Result<String> {
    let title: String = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
    if title.is_empty() {
        return Err(AppError::Invalid(MSG_EMPTY_TITLE.into()));
    }
    conversations::rename_conversation(store, id, &title)?;
    Ok(title)
}

/// Deletes a page with all its messages, condensed notes and search rows
/// (foreign keys cascade; see `store::conversations::delete_conversation`).
/// Refused while a reply is being written there.
pub fn delete(store: &Store, streams: &ActiveStreams, id: ConversationId) -> Result<()> {
    if streams.is_active(id) {
        return Err(AppError::Busy);
    }
    conversations::get_conversation(store, id)?;
    conversations::delete_conversation(store, id)
}

/// Every page, newest first, optionally filtered by `search`.
#[tauri::command]
#[specta::specta]
pub fn list_conversations(
    state: State<'_, AppState>,
    search: Option<String>,
) -> Result<Vec<ConversationSummary>> {
    list(&*state.store()?, search.as_deref())
}

/// Give a page a new name. Returns the name as saved.
#[tauri::command]
#[specta::specta]
pub fn rename_conversation(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    title: String,
) -> Result<String> {
    rename(&*state.store()?, conversation_id, &title)
}

/// Delete a page and everything on it. This cannot be undone.
#[tauri::command]
#[specta::specta]
pub fn delete_conversation(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
) -> Result<()> {
    let store = state.store()?;
    delete(&store, &state.active_streams, conversation_id)?;
    // Squeeze the deleted text out of the file, in the background: the
    // page is already gone from the list.
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = store.vacuum() {
            crate::log_error!("vacuum after deleting a page failed: {e:?}");
        }
    });
    Ok(())
}

/// A page's model: its name, whether it can be used and, when it cannot,
/// the model to offer instead. A page whose model is gone opens read-only.
#[tauri::command]
#[specta::specta]
pub fn get_page_model(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
) -> Result<PageModel> {
    router::page_model(
        &*state.store()?,
        &crate::catalog::load(),
        &state.router,
        conversation_id,
    )
}

/// Gives a page another model and notes the switch in the page. The model
/// loads on the page's next send. Refused while that page writes a reply.
#[tauri::command]
#[specta::specta]
pub fn set_page_model(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    model: ModelRef,
) -> Result<PageModel> {
    router::set_page_model(
        &*state.store()?,
        &state.router,
        &crate::catalog::load(),
        conversation_id,
        model,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::*;
    use crate::store::testutil::fresh;
    use std::sync::Arc;

    fn page(s: &Store, title: &str, text: &str) -> ConversationId {
        let c = create_conversation(s, title, None, None).unwrap();
        insert_message(s, NewMessage::user(c, None, text)).unwrap();
        c
    }

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn blank_search_lists_everything() {
        let (_d, _k, s) = fresh();
        page(&s, "Bread", "sourdough starter");
        page(&s, "Trip", "mountains in spring");
        assert_eq!(list(&s, Some("   ")).unwrap().len(), 2);
        assert_eq!(list(&s, None).unwrap().len(), 2);
        let hits = list(&s, Some(" sourd ")).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Bread");
    }

    #[test]
    fn rename_trims_and_refuses_empty_names() {
        let (_d, _k, s) = fresh();
        let c = page(&s, "New page", "hi");
        assert_eq!(
            rename(&s, c, "  A   quiet  weekend ").unwrap(),
            "A quiet weekend"
        );
        assert_eq!(get_conversation(&s, c).unwrap().title, "A quiet weekend");
        assert!(
            matches!(rename(&s, c, "  \n "), Err(AppError::Invalid(m)) if m == MSG_EMPTY_TITLE)
        );
        let long = "é".repeat(MAX_TITLE_CHARS + 30);
        assert_eq!(
            rename(&s, c, &long).unwrap().chars().count(),
            MAX_TITLE_CHARS
        );
        assert!(matches!(
            rename(&s, ConversationId(999), "x"),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn delete_removes_messages_condensations_and_search_rows() {
        let (_d, _k, s) = fresh();
        let c = page(&s, "Bread", "sourdough starter");
        let keep = page(&s, "Trip", "mountains");
        let m = root_messages(&s, c).unwrap()[0].id;
        insert_condensation(
            &s,
            NewCondensation {
                conversation_id: c,
                first_message_id: m,
                last_message_id: m,
                summary: "notes".into(),
                token_count: 3,
            },
        )
        .unwrap();
        delete(&s, &ActiveStreams::default(), c).unwrap();
        assert_eq!(count(&s, "SELECT COUNT(*) FROM messages"), 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM condensations"), 0);
        assert_eq!(
            count(
                &s,
                "SELECT COUNT(*) FROM messages_fts WHERE messages_fts MATCH 'sourdough'"
            ),
            0
        );
        assert_eq!(list(&s, None).unwrap()[0].id, keep);
        assert!(matches!(
            delete(&s, &ActiveStreams::default(), c),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn delete_is_refused_while_a_reply_is_written() {
        let (_d, _k, s) = fresh();
        let c = page(&s, "Bread", "hi");
        let streams = Arc::new(ActiveStreams::default());
        let guard = streams.reserve(c).unwrap();
        assert!(matches!(delete(&s, &streams, c), Err(AppError::Busy)));
        drop(guard);
        delete(&s, &streams, c).unwrap();
    }
}
