//! Canvas commands: the page's working document.

use crate::AppState;
use crate::chat::attachments::{self, AttachmentInfo};
use crate::chat::canvas::{self, MAX_CANVAS_CHARS, MSG_CANVAS_TOO_LONG, MSG_NO_CANVAS};
use crate::chat::export;
use crate::error::AppError;
use crate::store::canvas::{self as store_canvas, Canvas};
use crate::store::conversations::{self, ConversationId, MessageId};
use tauri::State;

fn check_content(content: &str) -> Result<(), AppError> {
    if content.chars().count() > MAX_CANVAS_CHARS {
        return Err(AppError::Invalid(MSG_CANVAS_TOO_LONG.into()));
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_canvas(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
) -> Result<Option<Canvas>, AppError> {
    let store = state.store()?;
    store_canvas::get(&store, conversation_id)
}

/// Opens or replaces a page's canvas. The title is trimmed and cut to 80
/// characters; an empty title becomes "Canvas".
#[tauri::command]
#[specta::specta]
pub fn open_canvas(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    title: String,
    lang: Option<String>,
    content: String,
) -> Result<Canvas, AppError> {
    let store = state.store()?;
    conversations::get_conversation(&store, conversation_id)?;
    check_content(&content)?;
    let title: String = title.trim().chars().take(80).collect();
    let title = if title.is_empty() {
        "Canvas".to_string()
    } else {
        title
    };
    let lang = lang.as_deref().map(str::trim).filter(|l| !l.is_empty());
    store_canvas::open(&store, conversation_id, &title, lang, &content)
}

#[tauri::command]
#[specta::specta]
pub fn save_canvas(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    content: String,
) -> Result<(), AppError> {
    let store = state.store()?;
    check_content(&content)?;
    store_canvas::save_content(&store, conversation_id, &content)
}

#[tauri::command]
#[specta::specta]
pub fn set_canvas_open(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    open: bool,
) -> Result<(), AppError> {
    let store = state.store()?;
    store_canvas::set_open(&store, conversation_id, open)
}

#[tauri::command]
#[specta::specta]
pub fn undo_canvas(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
) -> Result<Canvas, AppError> {
    let store = state.store()?;
    store_canvas::undo(&store, conversation_id)
}

#[tauri::command]
#[specta::specta]
pub async fn attach_canvas(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    leaf_id: Option<MessageId>,
) -> Result<AttachmentInfo, AppError> {
    let store = state.store()?;
    let cv = store_canvas::get(&store, conversation_id)?
        .ok_or_else(|| AppError::Invalid(MSG_NO_CANVAS.into()))?;
    let engine = state
        .router
        .engine_for_unslotted(&store, Some(conversation_id))
        .await?;
    let filename = canvas::file_name(&cv.title);
    let byte_size = cv.content.len().min(u32::MAX as usize) as u32;
    attachments::hold_text(
        &store,
        &*engine,
        &state.pending,
        filename,
        cv.content,
        byte_size,
        Some(conversation_id),
        leaf_id,
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub fn save_canvas_file(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    path: String,
) -> Result<(), AppError> {
    let store = state.store()?;
    let cv = store_canvas::get(&store, conversation_id)?
        .ok_or_else(|| AppError::Invalid(MSG_NO_CANVAS.into()))?;
    let dest = std::path::Path::new(&path);
    std::fs::write(dest, cv.content).map_err(|e| {
        let what = match dest.extension() {
            Some(ext) => format!("a file (.{})", ext.to_string_lossy()),
            None => "a folder".to_string(),
        };
        crate::log_error!("canvas save failed for {what}: {e}");
        AppError::Invalid(export::MSG_WRITE_FAILED.into())
    })
}
