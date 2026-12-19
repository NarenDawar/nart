//! Chat commands and the `chat://stream` event.
//!
//! A send returns as soon as the messages are saved (after any condensing);
//! the reply is then written in the background and reported through
//! `chat://stream` events. Listen before sending, and match events on
//! `assistantMessageId`: the `condensed` / `warning` notices may arrive
//! before the command's result does.
//!
//! The engine comes from the router: a send loads the page's model if
//! another one is loaded (see `engine::router`).

use crate::AppState;
use crate::chat::attachments::{self, AttachmentInfo, PageRoom};
use crate::chat::images;
use crate::chat::service::{self, ChatStream, PreparedReply, SendResult, Thread};
use crate::error::AppError;
use crate::store::Store;
use crate::store::conversations::{self as saved, ConversationId, MessageId};
use crate::store::projects::ProjectId;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

/// What a picture on page `conversation_id` (None: a new page, so the default model) would meet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PictureStatus {
    pub state: PictureState,
    /// The local model, for downloading its add-on.
    pub model_id: Option<i64>,
    pub model_name: String,
    pub addon_bytes: Option<u64>,
    /// For `unable`: the plain reason to show.
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PictureState {
    Ready,
    NeedsAddon,
    Unable,
}

impl tauri_specta::Event for ChatStream {
    const NAME: &'static str = "chat://stream";
}

fn spawn_reply(app: AppHandle, store: Arc<Store>, p: PreparedReply) {
    tauri::async_runtime::spawn(async move {
        let emit = move |ev: ChatStream| {
            let _ = app.emit(<ChatStream as tauri_specta::Event>::NAME, ev);
        };
        service::run_reply(&store, p, &emit).await;
    });
}

/// Send `text` as a reply to `parent_id` (or as the first message), in an
/// existing conversation or, with `conversation_id` = null, a new one.
/// `attachment_ids` are files picked with `attach_file`; each can be sent once.
/// An unknown or already used id is refused before anything is saved.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn send_message(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: Option<ConversationId>,
    parent_id: Option<MessageId>,
    text: String,
    attachment_ids: Vec<i64>,
    think: bool,
    web: bool,
    project_id: Option<ProjectId>,
) -> Result<SendResult, AppError> {
    let store = state.store()?;
    let project = match conversation_id {
        None => project_id,
        Some(c) => crate::store::conversations::project_of(&store, c)
            .ok()
            .flatten(),
    };
    let sources = crate::rag::retrieve::retrieve(&app, &store, project, &text).await;
    let engines = state.page_engines(store.clone());
    let p = attachments::with_taken(&state.pending, &attachment_ids, |files| {
        let (store, engines) = (&store, &engines);
        let (streams, text) = (&state.active_streams, &text);
        let sources = sources;
        async move {
            service::send_message(
                store,
                engines,
                streams,
                conversation_id,
                parent_id,
                text,
                &files,
                think,
                web,
                project_id,
                sources,
            )
            .await
        }
    })
    .await?;
    let mut p = p;
    p.attach_door(state.door()?);
    p.add_connections(&store, &state.connections);
    let result = p.result;
    spawn_reply(app, store, p);
    Ok(result)
}

/// What the page's model can do with the web tools, and where web searches go.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WebAvailability {
    pub available: bool,
    pub provider: String,
}

/// Whether the model that answers this page (or a new page) can use the web tools.
#[tauri::command]
#[specta::specta]
pub async fn web_available(
    state: State<'_, AppState>,
    conversation_id: Option<ConversationId>,
) -> Result<WebAvailability, AppError> {
    let store = state.store()?;
    // Unslotted: asking must never mark the page as writing a reply.
    let engine = state
        .router
        .engine_for_unslotted(&store, conversation_id)
        .await?;
    let available = engine.uses_tools().await;
    let provider = match crate::commands::settings::searxng_url(&store) {
        Some(url) => crate::tools::web::Provider::SearXng(url),
        None => crate::tools::web::Provider::DuckDuckGo,
    };
    Ok(WebAvailability {
        available,
        provider: provider.name(),
    })
}

/// Write a new reply next to `assistant_message_id` (a new sibling).
#[tauri::command]
#[specta::specta]
pub async fn regenerate(
    app: AppHandle,
    state: State<'_, AppState>,
    assistant_message_id: MessageId,
) -> Result<SendResult, AppError> {
    let store = state.store()?;
    let engines = state.page_engines(store.clone());
    let mut p = service::regenerate(
        &store,
        &engines,
        &state.active_streams,
        assistant_message_id,
    )
    .await?;
    p.attach_door(state.door()?);
    p.add_connections(&store, &state.connections);
    let result = p.result;
    spawn_reply(app, store, p);
    Ok(result)
}

/// Save `text` as a new version of `user_message_id` (a new sibling) and reply to it.
/// `attachment_ids` null keeps the files the message had; a list uses exactly
/// those picked files instead.
#[tauri::command]
#[specta::specta]
pub async fn edit_message(
    app: AppHandle,
    state: State<'_, AppState>,
    user_message_id: MessageId,
    text: String,
    attachment_ids: Option<Vec<i64>>,
) -> Result<SendResult, AppError> {
    let store = state.store()?;
    let project = crate::store::conversations::get_message(&store, user_message_id)
        .ok()
        .and_then(|m| {
            crate::store::conversations::project_of(&store, m.conversation_id)
                .ok()
                .flatten()
        });
    let sources = crate::rag::retrieve::retrieve(&app, &store, project, &text).await;
    let engines = state.page_engines(store.clone());
    let mut p = match attachment_ids {
        None => {
            service::edit_message(
                &store,
                &engines,
                &state.active_streams,
                user_message_id,
                &text,
                None,
                sources,
            )
            .await?
        }
        Some(ids) => {
            attachments::with_taken(&state.pending, &ids, |files| {
                let (store, engines) = (&store, &engines);
                let (streams, text) = (&state.active_streams, &text);
                let sources = sources;
                async move {
                    service::edit_message(
                        store,
                        engines,
                        streams,
                        user_message_id,
                        text,
                        Some(&files),
                        sources,
                    )
                    .await
                }
            })
            .await?
        }
    };
    p.attach_door(state.door()?);
    p.add_connections(&store, &state.connections);
    let result = p.result;
    spawn_reply(app, store, p);
    Ok(result)
}

/// Stop the reply being written. Does nothing if it already finished.
#[tauri::command]
#[specta::specta]
pub fn stop_generation(state: State<'_, AppState>, assistant_message_id: MessageId) {
    service::stop_generation(&state.active_streams, assistant_message_id);
}

/// The branch ending at `leaf_id` (or the conversation's active branch).
/// Memory is measured only when the page's own model is loaded; opening a
/// page never loads a model.
#[tauri::command]
#[specta::specta]
pub async fn get_thread(
    state: State<'_, AppState>,
    conversation_id: ConversationId,
    leaf_id: Option<MessageId>,
) -> Result<Thread, AppError> {
    let store = state.store()?;
    let engine = state.router.loaded_for(&store, Some(conversation_id));
    service::get_thread(&store, engine.as_deref(), conversation_id, leaf_id).await
}

/// Make the newest branch through `message_id` the active one and return it.
#[tauri::command]
#[specta::specta]
pub async fn switch_branch(
    state: State<'_, AppState>,
    message_id: MessageId,
) -> Result<Thread, AppError> {
    let store = state.store()?;
    let page = crate::store::conversations::get_message(&store, message_id)?.conversation_id;
    let engine = state.router.loaded_for(&store, Some(page));
    service::switch_branch(&store, engine.as_deref(), message_id).await
}

/// What a picture on `conversation_id` (None: a new page) would meet.
#[tauri::command]
#[specta::specta]
pub fn picture_status(
    state: State<'_, AppState>,
    conversation_id: Option<ConversationId>,
) -> Result<PictureStatus, AppError> {
    let store = state.store()?;
    crate::engine::router::picture_status(&store, &crate::catalog::load(), conversation_id)
}

/// Read a clipboard picture, count its tokens and hold it for the next send.
#[tauri::command]
#[specta::specta]
pub async fn attach_picture(
    state: State<'_, AppState>,
    data_base64: String,
    name: String,
    conversation_id: Option<ConversationId>,
    leaf_id: Option<MessageId>,
) -> Result<AttachmentInfo, AppError> {
    let bytes = STANDARD
        .decode(data_base64.as_bytes())
        .map_err(|_| AppError::UnsupportedFile(images::MSG_NOT_PICTURE.into()))?;
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let name = if name.is_empty() {
        "Pasted picture.png".to_string()
    } else {
        name.to_string()
    };
    let store = state.store()?;
    let engine = state
        .router
        .engine_for_unslotted(&store, conversation_id)
        .await?;
    attachments::attach_picture_bytes(
        &store,
        &*engine,
        &state.pending,
        bytes,
        name,
        conversation_id,
        leaf_id,
    )
    .await
}

/// A saved picture as a data URL, or its thumbnail when `thumb` is true.
#[tauri::command]
#[specta::specta]
pub fn attachment_picture(
    state: State<'_, AppState>,
    id: i64,
    thumb: bool,
) -> Result<String, AppError> {
    let store = state.store()?;
    let attachment = saved::attachment_by_id(&store, id)?;
    let picture = attachment.picture.ok_or(AppError::NotFound)?;
    let bytes = if thumb {
        images::thumbnail(&picture.jpeg)?
    } else {
        picture.jpeg
    };
    Ok(images::data_url(&bytes))
}

/// Read a text or PDF file, count its tokens and hold it for the next send.
/// `conversation_id` / `leaf_id` name the page and branch the file is for, so
/// the result can say how much room is left there. The file is read only from
/// `path`, and only after its size is checked. Counting needs the page's
/// model, so it is loaded if another one is.
#[tauri::command]
#[specta::specta]
pub async fn attach_file(
    state: State<'_, AppState>,
    path: String,
    conversation_id: Option<ConversationId>,
    leaf_id: Option<MessageId>,
) -> Result<AttachmentInfo, AppError> {
    let store = state.store()?;
    let engine = state
        .router
        .engine_for_unslotted(&store, conversation_id)
        .await?;
    attachments::attach(
        &store,
        &*engine,
        &state.pending,
        Path::new(&path),
        conversation_id,
        leaf_id,
    )
    .await
}

/// Free tokens on a page's branch and the most one message can hold there,
/// so picked files can be re-checked when the branch changes.
#[tauri::command]
#[specta::specta]
pub async fn page_room(
    state: State<'_, AppState>,
    conversation_id: Option<ConversationId>,
    leaf_id: Option<MessageId>,
) -> Result<PageRoom, AppError> {
    let store = state.store()?;
    let engine = state
        .router
        .engine_for_unslotted(&store, conversation_id)
        .await?;
    service::page_room(&store, &*engine, conversation_id, leaf_id).await
}

/// Forget a picked file (its chip was removed). Harmless for an unknown id.
#[tauri::command]
#[specta::specta]
pub fn drop_attachment(state: State<'_, AppState>, id: i64) {
    state.pending.drop_one(id);
}

#[cfg(test)]
mod tests {
    use crate::chat::memory::KEEP_RECENT;
    use crate::chat::prompt::SUMMARY_PREFIX;
    use crate::chat::service::*;
    use crate::chat::titles::DEFAULT_TITLE;
    use crate::chat::tree;
    use crate::engine::{FakeEngine, MSG_INTERRUPTED, Role, StreamEvent};
    use crate::error::AppError;
    use crate::store::Store;
    use crate::store::conversations::*;
    use crate::store::testutil::fresh;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Rig {
        _d: tempfile::TempDir,
        _k: crate::store::key::MemoryKeySource,
        store: Store,
        engine: FakeEngine,
        streams: Arc<ActiveStreams>,
        events: Arc<Mutex<Vec<ChatStream>>>,
    }

    fn rig(ctx: u32) -> Rig {
        let (d, k, store) = fresh();
        Rig {
            _d: d,
            _k: k,
            store,
            engine: FakeEngine::new(ctx),
            streams: Arc::new(ActiveStreams::default()),
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    impl Rig {
        fn emitter(&self) -> impl Fn(ChatStream) + Send + Sync + use<> {
            let events = self.events.clone();
            move |ev| events.lock().unwrap().push(ev)
        }

        async fn run(&self, p: PreparedReply) -> ReplyOutcome {
            let emit = self.emitter();
            run_reply(&self.store, p, &emit).await
        }

        async fn send(
            &self,
            c: Option<ConversationId>,
            parent: Option<MessageId>,
            text: &str,
        ) -> crate::error::Result<SendResult> {
            let p = send_message(
                &self.store,
                &self.engine,
                &self.streams,
                c,
                parent,
                text,
                &[],
                false,
                false,
                None,
                Vec::new(),
            )
            .await?;
            let r = p.result;
            self.run(p).await;
            Ok(r)
        }

        async fn send_thinking(
            &self,
            c: Option<ConversationId>,
            parent: Option<MessageId>,
            text: &str,
        ) -> crate::error::Result<SendResult> {
            let p = send_message(
                &self.store,
                &self.engine,
                &self.streams,
                c,
                parent,
                text,
                &[],
                true,
                false,
                None,
                Vec::new(),
            )
            .await?;
            let r = p.result;
            self.run(p).await;
            Ok(r)
        }

        fn events(&self) -> Vec<ChatStream> {
            self.events.lock().unwrap().clone()
        }

        fn kinds(&self, id: MessageId) -> Vec<StreamKind> {
            self.events()
                .iter()
                .filter(|e| e.assistant_message_id == id)
                .map(|e| e.kind)
                .collect()
        }

        fn count(&self, sql: &str) -> i64 {
            self.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
        }
    }

    fn words(n: usize, tag: &str) -> String {
        (0..n)
            .map(|i| format!("{tag}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[tokio::test]
    async fn send_streams_and_saves_complete_reply() {
        let r = rig(4096);
        r.engine.push_reply("hello big world");
        let res = r.send(None, None, "hi there").await.unwrap();

        let tokens: Vec<String> = r
            .events()
            .iter()
            .filter(|e| e.kind == StreamKind::Token)
            .map(|e| e.text.clone().unwrap())
            .collect();
        assert_eq!(tokens, vec!["hello", " big", " world"]);
        let kinds = r.kinds(res.assistant_message_id);
        let done_at = kinds.iter().position(|k| *k == StreamKind::Done).unwrap();
        assert!(kinds[..done_at].iter().all(|k| *k == StreamKind::Token));

        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Complete);
        assert_eq!(a.content, "hello big world");
        assert_eq!(a.parent_id, Some(res.user_message_id));
        let u = get_message(&r.store, res.user_message_id).unwrap();
        assert_eq!(u.content, "hi there");
        let conv = get_conversation(&r.store, res.conversation_id).unwrap();
        assert_eq!(conv.active_leaf_id, Some(res.assistant_message_id));

        // what the model read: one system message, then the question
        let req = &r.engine.requests()[0];
        assert_eq!(req.messages.len(), 2);
        assert_eq!(req.messages[0].role, Role::System);
        assert_eq!(req.messages[0].content, DEFAULT_SYSTEM_PROMPT);
        assert_eq!(req.messages[1].content, "hi there");
        assert!(!r.streams.is_active(res.conversation_id));

        // a follow-up continues the branch
        r.engine.push_reply("second answer");
        let res2 = r
            .send(
                Some(res.conversation_id),
                Some(res.assistant_message_id),
                "more",
            )
            .await
            .unwrap();
        let thread = get_thread(&r.store, Some(&r.engine), res.conversation_id, None)
            .await
            .unwrap();
        assert_eq!(thread.messages.len(), 4);
        assert_eq!(thread.leaf_id, Some(res2.assistant_message_id));
        assert!(thread.memory.is_some());
    }

    #[tokio::test]
    async fn about_you_facts_are_added_to_the_system_prompt() {
        let r = rig(4096);
        crate::store::about::add(&r.store, "I live in Lisbon.").unwrap();
        r.engine.push_reply("ok");
        r.send(None, None, "hi").await.unwrap();
        let req = &r.engine.requests()[0];
        let block = crate::store::about::prompt_block(&r.store).unwrap();
        assert_eq!(
            req.messages[0].content,
            format!("{DEFAULT_SYSTEM_PROMPT}\n\n{block}")
        );
        assert!(req.messages[0].content.ends_with(&format!("\n\n{block}")));
    }

    #[tokio::test]
    async fn about_you_disabled_sends_the_preset_prompt_alone() {
        let r = rig(4096);
        crate::store::about::add(&r.store, "I live in Lisbon.").unwrap();
        crate::store::about::set_enabled(&r.store, false).unwrap();
        r.engine.push_reply("ok");
        r.send(None, None, "hi").await.unwrap();
        let req = &r.engine.requests()[0];
        assert_eq!(req.messages[0].content, DEFAULT_SYSTEM_PROMPT);
    }

    #[tokio::test]
    async fn stop_saves_partial_as_stopped() {
        let r = rig(4096);
        let full = words(200, "w");
        r.engine.push_reply(&full);
        r.engine.set_delay(Some(Duration::from_millis(10)));
        let p = send_message(
            &r.store,
            &r.engine,
            &r.streams,
            None,
            None,
            "go",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let res = p.result;
        let stopper = async {
            loop {
                let n = r
                    .events()
                    .iter()
                    .filter(|e| e.kind == StreamKind::Token)
                    .count();
                if n >= 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            stop_generation(&r.streams, res.assistant_message_id);
        };
        let (out, ()) = tokio::join!(r.run(p), stopper);
        assert_eq!(out.status, MessageStatus::Stopped);
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Stopped);
        assert!(!a.content.is_empty());
        assert!(full.starts_with(&a.content));
        assert!(a.content.len() < full.len());
        // everything streamed is saved (final flush, no lost tail)
        let streamed: String = r
            .events()
            .iter()
            .filter(|e| e.kind == StreamKind::Token)
            .map(|e| e.text.clone().unwrap())
            .collect();
        assert_eq!(a.content, streamed);
        assert_eq!(
            r.kinds(res.assistant_message_id).last(),
            Some(&StreamKind::Stopped)
        );
        assert!(!r.streams.is_active(res.conversation_id));
        // stopping again, or an unknown reply, is harmless
        stop_generation(&r.streams, res.assistant_message_id);
        stop_generation(&r.streams, MessageId(9999));
    }

    #[tokio::test]
    async fn stream_error_marks_message_interrupted() {
        let r = rig(4096);
        r.engine.push_script(vec![
            StreamEvent::Token("a".into()),
            StreamEvent::Token(" b".into()),
            StreamEvent::Token(" c".into()),
            StreamEvent::Error(MSG_INTERRUPTED.into()),
        ]);
        let res = r.send(None, None, "question").await.unwrap();
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Interrupted);
        assert_eq!(a.content, "a b c");
        let last = r.events().last().unwrap().clone();
        assert_eq!(last.kind, StreamKind::Error);
        assert_eq!(last.text.as_deref(), Some(MSG_INTERRUPTED));
        // no title from a failed reply
        assert_eq!(
            get_conversation(&r.store, res.conversation_id)
                .unwrap()
                .title,
            DEFAULT_TITLE
        );
        assert!(!r.streams.is_active(res.conversation_id));
    }

    #[tokio::test]
    async fn engine_down_before_any_token_marks_error() {
        let r = rig(4096);
        r.engine
            .fail_with(Some("The model is not running. Restart the app."));
        let res = r.send(None, None, "question").await.unwrap();
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Error);
        assert_eq!(a.content, "");
        assert_eq!(r.kinds(res.assistant_message_id), vec![StreamKind::Error]);
        assert!(!r.streams.is_active(res.conversation_id));
    }

    #[tokio::test]
    async fn regenerate_creates_sibling() {
        let r = rig(4096);
        r.engine.push_reply("one").push_reply("A title");
        let first = r.send(None, None, "q").await.unwrap();
        r.engine.push_reply("two");
        let p = regenerate(&r.store, &r.engine, &r.streams, first.assistant_message_id)
            .await
            .unwrap();
        let second = p.result;
        r.run(p).await;

        assert_eq!(second.user_message_id, first.user_message_id);
        assert_eq!(second.conversation_id, first.conversation_id);
        let info = tree::siblings(&r.store, second.assistant_message_id).unwrap();
        assert_eq!((info.index, info.count), (1, 2));
        let conv = get_conversation(&r.store, first.conversation_id).unwrap();
        assert_eq!(conv.active_leaf_id, Some(second.assistant_message_id));
        assert_eq!(
            get_message(&r.store, second.assistant_message_id)
                .unwrap()
                .content,
            "two"
        );
        // the old reply is not sent back to the model
        let req = r.engine.requests().last().unwrap().clone();
        assert!(req.messages.iter().all(|m| m.content != "one"));

        // switching back shows the first reply
        let t = switch_branch(&r.store, Some(&r.engine), first.assistant_message_id)
            .await
            .unwrap();
        assert_eq!(t.leaf_id, Some(first.assistant_message_id));
        assert_eq!(t.messages.last().unwrap().siblings.count, 2);
        let conv = get_conversation(&r.store, first.conversation_id).unwrap();
        assert_eq!(conv.active_leaf_id, Some(first.assistant_message_id));

        // only a reply can be regenerated
        assert!(matches!(
            regenerate(&r.store, &r.engine, &r.streams, first.user_message_id).await,
            Err(AppError::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn edit_creates_user_sibling_and_reply() {
        let r = rig(4096);
        r.engine.push_reply("r1").push_reply("Title");
        let first = r.send(None, None, "first question").await.unwrap();
        r.engine.push_reply("r2 here");
        let p = edit_message(
            &r.store,
            &r.engine,
            &r.streams,
            first.user_message_id,
            "second question",
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let second = p.result;
        r.run(p).await;

        assert_ne!(second.user_message_id, first.user_message_id);
        let u2 = get_message(&r.store, second.user_message_id).unwrap();
        assert_eq!(u2.content, "second question");
        assert_eq!(u2.parent_id, None);
        let info = tree::siblings(&r.store, second.user_message_id).unwrap();
        assert_eq!((info.index, info.count), (1, 2));
        let a2 = get_message(&r.store, second.assistant_message_id).unwrap();
        assert_eq!(a2.parent_id, Some(second.user_message_id));
        assert_eq!(a2.content, "r2 here");
        assert_eq!(a2.status, MessageStatus::Complete);
        let req = r.engine.requests().last().unwrap().clone();
        assert!(req.messages.iter().any(|m| m.content == "second question"));
        assert!(req.messages.iter().all(|m| m.content != "first question"));
        // the original message is untouched
        assert_eq!(
            get_message(&r.store, first.user_message_id)
                .unwrap()
                .content,
            "first question"
        );
        // only a user message can be edited
        assert!(matches!(
            edit_message(
                &r.store,
                &r.engine,
                &r.streams,
                first.assistant_message_id,
                "x",
                None,
                Vec::new()
            )
            .await,
            Err(AppError::Invalid(_))
        ));
    }

    /// A conversation of `n` alternating messages of `w` words, active leaf set.
    fn long_chat(s: &Store, n: usize, w: usize) -> (ConversationId, MessageId) {
        let c = create_conversation(s, "Long one", None, None).unwrap();
        let mut parent = None;
        for i in 0..n {
            let mut m = NewMessage::user(c, parent, &words(w, &format!("m{i}x")));
            if i % 2 == 1 {
                m.role = Role::Assistant;
            }
            parent = Some(insert_message(s, m).unwrap());
        }
        set_active_leaf(s, c, parent.unwrap()).unwrap();
        (c, parent.unwrap())
    }

    #[tokio::test]
    async fn condenses_before_sending_when_needed() {
        // ctx 1000: reply reserve 250, usable 750. 10 x 66 words + 9-word system
        // prompt = 669 used; with 5 new words that is about 0.9 of the window.
        let r = rig(1000);
        let (c, leaf) = long_chat(&r.store, 10, 66);
        r.engine.push_reply("short notes about the earlier talk");
        r.engine.push_reply("final answer");
        let res = r
            .send(Some(c), Some(leaf), "one two three four five")
            .await
            .unwrap();

        let kinds = r.kinds(res.assistant_message_id);
        assert_eq!(kinds.first(), Some(&StreamKind::Condensed));
        let first_token = kinds.iter().position(|k| *k == StreamKind::Token).unwrap();
        assert!(first_token > 0);
        let conds = condensations_for(&r.store, c).unwrap();
        assert_eq!(conds.len(), 1);
        assert_eq!(conds[0].summary, "short notes about the earlier talk");

        // the reply request carries the summary and keeps the recent turns verbatim
        let reqs = r.engine.requests();
        assert_eq!(reqs.len(), 2);
        let sys = &reqs[1].messages[0];
        assert_eq!(sys.role, Role::System);
        assert!(sys.content.contains(SUMMARY_PREFIX));
        assert!(reqs[1].messages.len() > KEEP_RECENT);
        assert_eq!(
            reqs[1].messages.last().unwrap().content,
            "one two three four five"
        );
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Complete);

        let t = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        assert_eq!(t.condensations.len(), 1);
        assert_eq!(
            t.condensations[0].after_message_id,
            conds[0].last_message_id
        );
        assert_eq!(t.messages.len(), 12, "originals stay visible");
        let mem = t.memory.unwrap();
        assert!(mem.used < 669);
        assert_eq!(mem.capacity, 750);
    }

    #[test]
    fn reply_length_is_capped_at_the_memory_reserve() {
        use crate::chat::memory::reply_reserve;
        // R12: the room left, but never more than the reserve.
        assert_eq!(reply_max_tokens(2048, 10), reply_reserve(2048));
        assert_eq!(reply_reserve(2048), 512);
        assert_eq!(reply_max_tokens(8192, 100), 1024);
        assert_eq!(reply_max_tokens(2048, 1900), 148);
        assert_eq!(reply_max_tokens(2048, 2048), 16);
    }

    #[tokio::test]
    async fn replies_at_their_length_limit_never_strand_the_page() {
        // ctx 1000: reserve 250, usable 750. Every reply runs to its limit
        // (the model never stops on its own). Each send must still go through,
        // condensing when needed, and a whole reply must always fit.
        use crate::chat::memory::reply_reserve;
        let r = rig(1000);
        let mut conv = None;
        let mut leaf = None;
        for turn in 0..16 {
            let p = send_message(
                &r.store,
                &r.engine,
                &r.streams,
                conv,
                leaf,
                "go on please",
                &[],
                false,
                false,
                None,
                Vec::new(),
            )
            .await
            .unwrap_or_else(|e| panic!("turn {turn} refused: {e}"));
            let max = p.max_tokens();
            assert!(max <= reply_reserve(1000), "turn {turn}: {max}");
            let mut script: Vec<StreamEvent> = (0..max)
                .map(|i| StreamEvent::Token(format!(" w{turn}x{i}")))
                .collect();
            script.push(StreamEvent::Done {
                completion_tokens: max,
                length_limited: true,
            });
            r.engine.push_script(script);
            let res = p.result;
            let out = r.run(p).await;
            assert_eq!(out.status, MessageStatus::Complete, "turn {turn}");
            let last = r
                .events()
                .into_iter()
                .filter(|e| e.assistant_message_id == res.assistant_message_id)
                .find(|e| e.kind == StreamKind::Done)
                .unwrap();
            assert!(last.length_limited, "turn {turn}: done carries the flag");
            // what the model read plus the whole reply fits the context
            let req = r
                .engine
                .requests()
                .iter()
                .rev()
                .find(|q| q.max_tokens == max)
                .cloned()
                .unwrap();
            let prompt: u32 = req
                .messages
                .iter()
                .map(|m| m.content.split_whitespace().count() as u32)
                .sum();
            assert!(prompt + max <= 1000, "turn {turn}: {prompt} + {max}");
            conv = Some(res.conversation_id);
            leaf = Some(res.assistant_message_id);
        }
        assert!(
            !condensations_for(&r.store, conv.unwrap())
                .unwrap()
                .is_empty(),
            "the page recovered by condensing"
        );
    }

    #[tokio::test]
    async fn a_second_first_message_is_refused_but_editing_the_first_works() {
        let r = rig(4096);
        r.engine.push_reply("one").push_reply("Title");
        let first = r.send(None, None, "hello").await.unwrap();
        let c = first.conversation_id;
        // a send with no parent on a page that has messages would fork it
        let err = r.send(Some(c), None, "stray").await.unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_STALE_PAGE));
        assert_eq!(root_messages(&r.store, c).unwrap().len(), 1);
        assert_eq!(
            get_conversation(&r.store, c).unwrap().active_leaf_id,
            Some(first.assistant_message_id)
        );
        // editing the first message still makes a new first version
        r.engine.push_reply("two");
        let p = edit_message(
            &r.store,
            &r.engine,
            &r.streams,
            first.user_message_id,
            "hi",
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        r.run(p).await;
        assert_eq!(root_messages(&r.store, c).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn condense_failure_warns_and_still_sends() {
        // Two long messages: nothing old enough to condense (KEEP_RECENT).
        let r = rig(1000);
        let (c, leaf) = long_chat(&r.store, 2, 320);
        r.engine.push_reply("still answered");
        let res = r.send(Some(c), Some(leaf), "a b c d e").await.unwrap();
        let kinds = r.kinds(res.assistant_message_id);
        assert_eq!(kinds.first(), Some(&StreamKind::Warning));
        assert_eq!(kinds.last(), Some(&StreamKind::Done));
        assert!(condensations_for(&r.store, c).unwrap().is_empty());
        // nothing was cut: both long messages were sent whole
        let req = r.engine.requests().last().unwrap().clone();
        assert_eq!(req.messages.len(), 4); // system, user, assistant, user
        let total: usize = req
            .messages
            .iter()
            .map(|m| m.content.split_whitespace().count())
            .sum();
        assert_eq!(total, 9 + 320 + 320 + 5);
    }

    #[tokio::test]
    async fn too_big_message_is_refused() {
        let r = rig(1000);
        let huge = words(800, "x");
        let err = r.send(None, None, &huge).await.unwrap_err();
        assert!(
            matches!(err, AppError::TooBig { needed: 800, .. }),
            "{err:?}"
        );
        assert_eq!(r.count("SELECT count(*) FROM conversations"), 0);
        assert_eq!(r.count("SELECT count(*) FROM messages"), 0);
        assert!(r.engine.requests().is_empty());

        // in an existing conversation too
        r.engine.push_reply("fine").push_reply("Title");
        let ok = r.send(None, None, "short").await.unwrap();
        let before = r.count("SELECT count(*) FROM messages");
        let err = r
            .send(
                Some(ok.conversation_id),
                Some(ok.assistant_message_id),
                &huge,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::TooBig { .. }));
        assert_eq!(r.count("SELECT count(*) FROM messages"), before);
        assert!(!r.streams.is_active(ok.conversation_id));
        assert!(err.to_string().contains("800"));
    }

    #[tokio::test]
    async fn first_exchange_sets_a_title() {
        let r = rig(4096);
        r.engine.push_reply("Here is how.");
        r.engine
            .push_reply("\"Baking Sourdough Bread At Home Tonight Easily.\"");
        let res = r.send(None, None, "how do I bake bread").await.unwrap();
        let conv = get_conversation(&r.store, res.conversation_id).unwrap();
        assert_ne!(conv.title, DEFAULT_TITLE);
        assert_eq!(conv.title, "Baking Sourdough Bread At Home Tonight");
        assert!(conv.title.split_whitespace().count() <= 6);
        let kinds = r.kinds(res.assistant_message_id);
        let done = kinds.iter().position(|k| *k == StreamKind::Done).unwrap();
        let title = kinds.iter().position(|k| *k == StreamKind::Title).unwrap();
        assert!(done < title, "done is not held back by titling");

        // later exchanges keep the title
        r.engine.push_reply("more");
        r.send(
            Some(res.conversation_id),
            Some(res.assistant_message_id),
            "again",
        )
        .await
        .unwrap();
        assert_eq!(r.engine.requests().len(), 3);
        assert_eq!(
            get_conversation(&r.store, res.conversation_id)
                .unwrap()
                .title,
            "Baking Sourdough Bread At Home Tonight"
        );
    }

    #[tokio::test]
    async fn title_failure_falls_back_to_first_words() {
        let r = rig(4096);
        r.engine.push_reply("Sure.");
        r.engine
            .push_script(vec![StreamEvent::Error("gone".into())]);
        let res = r
            .send(None, None, "plan a weekend trip to Porto in May")
            .await
            .unwrap();
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Complete);
        assert_eq!(
            get_conversation(&r.store, res.conversation_id)
                .unwrap()
                .title,
            "plan a weekend trip to Porto"
        );
    }

    #[tokio::test]
    async fn second_send_while_streaming_is_busy() {
        let r = rig(4096);
        r.engine.push_reply("one").push_reply("Title");
        let first = r.send(None, None, "q").await.unwrap();
        let held = send_message(
            &r.store,
            &r.engine,
            &r.streams,
            Some(first.conversation_id),
            Some(first.assistant_message_id),
            "next",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        assert!(r.streams.is_active(first.conversation_id));
        let busy = send_message(
            &r.store,
            &r.engine,
            &r.streams,
            Some(first.conversation_id),
            Some(first.assistant_message_id),
            "again",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await;
        assert!(matches!(busy, Err(AppError::Busy)));
        assert!(matches!(
            regenerate(&r.store, &r.engine, &r.streams, first.assistant_message_id).await,
            Err(AppError::Busy)
        ));
        // another conversation is not blocked
        r.engine.push_reply("other");
        r.send(None, None, "elsewhere").await.unwrap();
        r.run(held).await;
        assert!(!r.streams.is_active(first.conversation_id));
    }

    #[tokio::test]
    async fn reply_is_saved_while_streaming() {
        let r = rig(4096);
        r.engine.push_reply(&words(30, "t"));
        r.engine.set_delay(Some(Duration::from_millis(40)));
        let p = send_message(
            &r.store,
            &r.engine,
            &r.streams,
            None,
            None,
            "go",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let id = p.result.assistant_message_id;
        let peek = async {
            tokio::time::sleep(Duration::from_millis(700)).await;
            get_message(&r.store, id).unwrap()
        };
        let (out, mid) = tokio::join!(r.run(p), peek);
        assert_eq!(mid.status, MessageStatus::Streaming);
        assert!(!mid.content.is_empty(), "saved within 250 ms batches");
        assert!(mid.content.len() < out.content.len());
        assert_eq!(out.status, MessageStatus::Complete);
    }

    #[tokio::test]
    async fn bad_input_is_refused_before_anything_is_saved() {
        let r = rig(4096);
        assert!(matches!(
            r.send(None, None, "   ").await,
            Err(AppError::Invalid(m)) if m == MSG_EMPTY
        ));
        assert!(matches!(
            r.send(Some(ConversationId(77)), None, "hi").await,
            Err(AppError::NotFound)
        ));
        assert_eq!(r.count("SELECT count(*) FROM messages"), 0);
        // a parent from another conversation
        r.engine.push_reply("a").push_reply("T");
        let one = r.send(None, None, "one").await.unwrap();
        r.engine.push_reply("b").push_reply("T");
        let two = r.send(None, None, "two").await.unwrap();
        assert!(matches!(
            r.send(
                Some(two.conversation_id),
                Some(one.assistant_message_id),
                "x"
            )
            .await,
            Err(AppError::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn empty_thread_and_thread_without_engine() {
        let r = rig(4096);
        let c = create_conversation(&r.store, DEFAULT_TITLE, None, None).unwrap();
        let t = get_thread(&r.store, None, c, None).await.unwrap();
        assert!(t.messages.is_empty());
        assert_eq!(t.leaf_id, None);
        assert!(t.memory.is_none());
        assert_eq!(t.title, DEFAULT_TITLE);
    }

    #[tokio::test]
    async fn thread_shows_a_switch_marker_and_memory_ignores_it() {
        let r = rig(4096);
        r.engine.push_reply("a").push_reply("T");
        let sent = r.send(None, None, "hello there").await.unwrap();
        let c = sent.conversation_id;
        let before = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        assert!(before.messages.iter().all(|m| m.marker.is_none()));
        let k = insert_switch_marker(
            &r.store,
            c,
            &SwitchMarker {
                switch: "model".into(),
                to: "Qwen3.5 9B".into(),
                place: "remote".into(),
            },
        )
        .unwrap()
        .unwrap();
        let after = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        assert_eq!(after.leaf_id, Some(k));
        assert_eq!(after.messages.len(), before.messages.len() + 1);
        let last = after.messages.last().unwrap();
        assert_eq!(last.message.id, k);
        let m = last.marker.as_ref().unwrap();
        assert_eq!((m.to.as_str(), m.place.as_str()), ("Qwen3.5 9B", "remote"));
        assert_eq!((last.siblings.index, last.siblings.count), (0, 1));
        // Earlier messages show no marker, and the marker costs no memory.
        assert!(
            after.messages[..after.messages.len() - 1]
                .iter()
                .all(|m| m.marker.is_none())
        );
        assert_eq!(after.memory.unwrap().used, before.memory.unwrap().used);

        // A summary anchored on the marker is still shown, not orphaned.
        insert_condensation(
            &r.store,
            NewCondensation {
                conversation_id: c,
                first_message_id: sent.user_message_id,
                last_message_id: k,
                summary: "Earlier notes.".into(),
                token_count: 2,
            },
        )
        .unwrap();
        let with = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        assert_eq!(with.condensations.len(), 1);
        assert_eq!(with.condensations[0].after_message_id, k);
        assert!(
            with.messages
                .iter()
                .any(|m| m.message.id == with.condensations[0].after_message_id)
        );
    }

    fn file(name: &str, text: &str) -> NewAttachment {
        NewAttachment {
            filename: name.into(),
            extracted_text: text.into(),
            byte_size: text.len() as u32,
            picture: None,
        }
    }

    const BLOCK: &str = "<file name=\"notes.md\">\nbudget due Friday\n</file>\n\nWhen is it due?";

    impl Rig {
        async fn send_files(
            &self,
            c: Option<ConversationId>,
            parent: Option<MessageId>,
            text: &str,
            files: &[NewAttachment],
        ) -> crate::error::Result<SendResult> {
            let p = send_message(
                &self.store,
                &self.engine,
                &self.streams,
                c,
                parent,
                text,
                files,
                false,
                false,
                None,
                Vec::new(),
            )
            .await?;
            let r = p.result;
            self.run(p).await;
            Ok(r)
        }

        /// The last request whose final message ends with `last`.
        fn request_ending_with(&self, last: &str) -> crate::engine::ChatRequest {
            self.engine
                .requests()
                .into_iter()
                .rev()
                .find(|q| q.messages.last().is_some_and(|m| m.content.ends_with(last)))
                .unwrap_or_else(|| panic!("no request ended with {last:?}"))
        }
    }

    #[tokio::test]
    async fn files_are_saved_with_the_message_and_read_by_the_model_every_turn() {
        let r = rig(4096);
        r.engine.push_reply("It is due Friday.").push_reply("Title");
        let first = r
            .send_files(
                None,
                None,
                "When is it due?",
                &[file("notes.md", "budget due Friday")],
            )
            .await
            .unwrap();
        let c = first.conversation_id;
        assert_eq!(r.count("SELECT count(*) FROM attachments"), 1);
        // the typed text is stored as typed; the model reads the file block first
        assert_eq!(
            get_message(&r.store, first.user_message_id)
                .unwrap()
                .content,
            "When is it due?"
        );
        let req = r.request_ending_with("When is it due?");
        assert_eq!(req.messages[1].content, BLOCK);

        // the view learns the file's name, never its text
        let t = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        assert_eq!(t.messages[0].attachments.len(), 1);
        assert_eq!(t.messages[0].attachments[0].filename, "notes.md");
        assert!(t.messages[1].attachments.is_empty());

        // a later turn still carries the file, and memory counts it
        r.engine.push_reply("Yes.");
        r.send(Some(c), Some(first.assistant_message_id), "Sure?")
            .await
            .unwrap();
        let later = r.request_ending_with("Sure?");
        assert_eq!(later.messages[1].content, BLOCK);
        let with = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap()
            .memory
            .unwrap()
            .used;
        r.engine.push_reply("a").push_reply("T");
        let plain = r.send(None, None, "When is it due?").await.unwrap();
        let without = get_thread(&r.store, Some(&r.engine), plain.conversation_id, None)
            .await
            .unwrap()
            .memory
            .unwrap()
            .used;
        assert!(
            with > without + 3,
            "files count toward memory: {with} vs {without}"
        );

        // writing the reply again reuses the same file, it is not saved twice
        let read_file = |r: &Rig| {
            r.engine
                .requests()
                .iter()
                .filter(|q| q.messages.last().is_some_and(|m| m.content == BLOCK))
                .count()
        };
        let before = read_file(&r);
        r.engine.push_reply("again");
        let p = regenerate(&r.store, &r.engine, &r.streams, first.assistant_message_id)
            .await
            .unwrap();
        r.run(p).await;
        assert_eq!(r.count("SELECT count(*) FROM attachments"), 1);
        assert_eq!(read_file(&r), before + 1, "the new reply read the file");

        // deleting the page takes its files with it
        delete_conversation(&r.store, c).unwrap();
        assert_eq!(r.count("SELECT count(*) FROM attachments"), 0);
    }

    #[tokio::test]
    async fn an_edit_keeps_the_files_unless_it_is_given_others() {
        let r = rig(4096);
        r.engine.push_reply("a").push_reply("T");
        let first = r
            .send_files(
                None,
                None,
                "When is it due?",
                &[file("notes.md", "budget due Friday")],
            )
            .await
            .unwrap();
        let edit = |text: &'static str, files: Option<Vec<NewAttachment>>| {
            let r = &r;
            async move {
                r.engine.push_reply("ok");
                let p = edit_message(
                    &r.store,
                    &r.engine,
                    &r.streams,
                    first.user_message_id,
                    text,
                    files.as_deref(),
                    Vec::new(),
                )
                .await
                .unwrap();
                let id = p.result.user_message_id;
                r.run(p).await;
                attachments_for(&r.store, id)
                    .unwrap()
                    .into_iter()
                    .map(|a| a.filename)
                    .collect::<Vec<_>>()
            }
        };
        // no list: the original's file is copied to the new version
        assert_eq!(edit("Due when?", None).await, ["notes.md"]);
        assert_eq!(r.count("SELECT count(*) FROM attachments"), 2);
        let req = r.request_ending_with("Due when?");
        assert!(
            req.messages[1]
                .content
                .starts_with("<file name=\"notes.md\">")
        );
        // an empty list drops them; another list replaces them
        assert!(edit("No file now", Some(vec![])).await.is_empty());
        assert_eq!(
            edit("Other file", Some(vec![file("other.txt", "zzz")])).await,
            ["other.txt"]
        );
        // the original keeps its own
        assert_eq!(
            attachments_for(&r.store, first.user_message_id)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn a_file_bigger_than_the_window_is_refused_before_anything_is_saved() {
        let r = rig(1000);
        let big = file("huge.txt", &words(900, "x"));
        let err = r
            .send_files(None, None, "Read this", std::slice::from_ref(&big))
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::TooBig { needed, .. } if needed >= 900),
            "{err:?}"
        );
        assert_eq!(r.count("SELECT count(*) FROM messages"), 0);
        assert_eq!(r.count("SELECT count(*) FROM attachments"), 0);
        assert_eq!(r.count("SELECT count(*) FROM conversations"), 0);
        assert!(r.engine.requests().is_empty());
    }

    #[tokio::test]
    async fn file_tokens_are_part_of_the_condense_check() {
        // ctx 1000: usable 750. The page takes about 330, so a short message
        // fits without condensing; a short message with a 330-word file would
        // fill 88% of the window and must condense first.
        let r = rig(1000);
        let (c, leaf) = long_chat(&r.store, 8, 40);
        r.engine.push_reply("short notes").push_reply("answered");
        let res = r
            .send_files(
                Some(c),
                Some(leaf),
                "a b c",
                &[file("f.txt", &words(330, "f"))],
            )
            .await
            .unwrap();
        assert_eq!(
            r.kinds(res.assistant_message_id).first(),
            Some(&StreamKind::Condensed)
        );
        assert_eq!(condensations_for(&r.store, c).unwrap().len(), 1);

        // the same page and message without the file needs no condensing
        let r = rig(1000);
        let (c, leaf) = long_chat(&r.store, 8, 40);
        r.engine.push_reply("answered");
        let res = r.send(Some(c), Some(leaf), "a b c").await.unwrap();
        assert_eq!(
            r.kinds(res.assistant_message_id).first(),
            Some(&StreamKind::Token)
        );
        assert!(condensations_for(&r.store, c).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_file_needs_a_message_with_it() {
        let r = rig(4096);
        let err = r
            .send_files(None, None, "  ", &[file("a.txt", "text")])
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_EMPTY));
        assert_eq!(r.count("SELECT count(*) FROM attachments"), 0);
    }

    #[tokio::test]
    async fn a_condensation_that_keeps_only_file_names_says_so() {
        let r = rig(1000);
        let (c, leaf) = long_chat(&r.store, 10, 66);
        let first = root_messages(&r.store, c).unwrap()[0].id;
        r.store
            .conn()
            .execute(
                "INSERT INTO attachments (message_id, filename, extracted_text, byte_size)
                 VALUES (?1, 'big.txt', ?2, 1)",
                rusqlite::params![first.0, words(700, "f")],
            )
            .unwrap();
        r.engine.push_reply("notes").push_reply("answered");
        let res = r.send(Some(c), Some(leaf), "one two").await.unwrap();
        let notes: Vec<_> = r
            .events()
            .into_iter()
            .filter(|e| e.assistant_message_id == res.assistant_message_id)
            .filter(|e| e.kind == StreamKind::Warning)
            .filter_map(|e| e.text)
            .collect();
        assert!(notes.iter().any(|t| t == MSG_FILES_TRIMMED), "{notes:?}");
    }

    #[tokio::test]
    async fn page_room_reports_free_tokens_and_the_most_one_message_can_hold() {
        let r = rig(1000);
        let (c, leaf) = long_chat(&r.store, 4, 50);
        let pr = page_room(&r.store, &r.engine, Some(c), Some(leaf))
            .await
            .unwrap();
        assert_eq!(pr.limit, 750);
        assert!(pr.room < pr.limit && pr.room > 500, "{pr:?}");
        assert!(matches!(
            page_room(&r.store, &r.engine, Some(ConversationId(99)), Some(leaf)).await,
            Err(AppError::Invalid(_))
        ));
    }

    // ---- presets: what a page's preset changes in a request

    fn preset_named(r: &Rig, name: &str) -> crate::store::presets::Preset {
        crate::store::presets::list(&r.store)
            .unwrap()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap()
    }

    fn switch(
        r: &Rig,
        c: ConversationId,
        name: &str,
    ) -> crate::error::Result<crate::store::presets::Preset> {
        let id = preset_named(r, name).id;
        crate::commands::presets::apply_page_preset(&r.store, &r.streams, c, id)
    }

    fn leaf_of(r: &Rig, c: ConversationId) -> MessageId {
        get_conversation(&r.store, c)
            .unwrap()
            .active_leaf_id
            .unwrap()
    }

    #[tokio::test]
    async fn page_request_uses_its_preset() {
        let r = rig(4096);
        // A new page uses Balanced.
        r.engine.push_reply("a").push_reply("T");
        let first = r.send(None, None, "hi").await.unwrap();
        let req = r.engine.requests()[0].clone();
        let balanced = preset_named(&r, "Balanced");
        assert_eq!(req.temperature, 0.7);
        assert_eq!(req.top_k, balanced.top_k);
        assert_eq!(req.messages[0].content, balanced.system_prompt);

        // Precise gives 0.2 and its own settings and prompt.
        let c = first.conversation_id;
        switch(&r, c, "Precise").unwrap();
        r.engine.push_reply("b");
        r.send(Some(c), Some(leaf_of(&r, c)), "again")
            .await
            .unwrap();
        let req = r.engine.requests().last().unwrap().clone();
        let precise = preset_named(&r, "Precise");
        assert_eq!(req.temperature, 0.2);
        assert_eq!(req.top_p, 0.8);
        assert_eq!(req.top_k, Some(20));
        assert_eq!(req.min_p, Some(0.1));
        assert_eq!(req.repeat_penalty, Some(1.0));
        assert_eq!(req.messages[0].content, precise.system_prompt);
    }

    #[tokio::test]
    async fn a_preset_may_shorten_replies_and_an_empty_prompt_means_the_default() {
        use crate::store::presets::{PresetInput, save};
        let r = rig(4096);
        let p = save(
            &r.store,
            &PresetInput {
                id: None,
                name: "Short".into(),
                system_prompt: "  ".into(),
                temperature: None,
                top_p: None,
                top_k: None,
                min_p: None,
                repeat_penalty: None,
                max_tokens: Some(32),
                context_size: None,
            },
        )
        .unwrap();
        r.engine.push_reply("a").push_reply("T");
        let first = r.send(None, None, "hi").await.unwrap();
        let c = first.conversation_id;
        crate::commands::presets::apply_page_preset(&r.store, &r.streams, c, p.id).unwrap();
        r.engine.push_reply("b");
        r.send(Some(c), Some(leaf_of(&r, c)), "more").await.unwrap();
        let req = r.engine.requests().last().unwrap().clone();
        assert_eq!(req.max_tokens, 32);
        assert_eq!(req.messages[0].content, DEFAULT_SYSTEM_PROMPT);
        // Empty sampling falls back to the app's own values and sends no extras.
        assert_eq!(
            (req.temperature, req.top_p),
            (REPLY_TEMPERATURE, REPLY_TOP_P)
        );
        assert_eq!(
            (req.top_k, req.min_p, req.repeat_penalty),
            (None, None, None)
        );
    }

    #[tokio::test]
    async fn a_missing_preset_reads_as_balanced_without_a_marker() {
        let r = rig(4096);
        r.engine.push_reply("a").push_reply("T");
        let first = r.send(None, None, "hi").await.unwrap();
        let c = first.conversation_id;
        // An id from older data that points at nothing.
        let mut choice = get_engine_choice(&r.store, c).unwrap();
        choice.preset_id = Some(9999);
        set_engine_choice(&r.store, c, &choice).unwrap();
        let t = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        assert!(t.messages.iter().all(|m| m.marker.is_none()));
        r.engine.push_reply("b");
        r.send(Some(c), Some(leaf_of(&r, c)), "more").await.unwrap();
        let req = r.engine.requests().last().unwrap().clone();
        assert_eq!(req.temperature, 0.7);
        // Choosing Balanced for it is not a switch either.
        switch(&r, c, "Balanced").unwrap();
        assert_eq!(
            r.count("SELECT count(*) FROM messages WHERE marker IS NOT NULL"),
            0
        );
    }

    #[tokio::test]
    async fn preset_switch_adds_marker() {
        let r = rig(4096);
        r.engine.push_reply("a").push_reply("T");
        let first = r.send(None, None, "hi").await.unwrap();
        let c = first.conversation_id;
        let before = leaf_of(&r, c);
        switch(&r, c, "Creative").unwrap();
        let after = leaf_of(&r, c);
        assert_ne!(before, after);
        let t = get_thread(&r.store, Some(&r.engine), c, None)
            .await
            .unwrap();
        let m = t.messages.last().unwrap().marker.clone().unwrap();
        assert_eq!((m.switch.as_str(), m.to.as_str()), ("preset", "Creative"));
        assert_eq!(m.place, "local");
        assert_eq!(
            get_engine_choice(&r.store, c).unwrap().preset_id,
            Some(preset_named(&r, "Creative").id.0)
        );
        // The same preset again changes nothing.
        switch(&r, c, "Creative").unwrap();
        assert_eq!(leaf_of(&r, c), after);
        // A page with nothing in it takes the preset with no marker.
        let empty = create_conversation(&r.store, DEFAULT_TITLE, None, None).unwrap();
        switch(&r, empty, "Precise").unwrap();
        assert_eq!(
            r.count("SELECT count(*) FROM messages WHERE marker IS NOT NULL"),
            1
        );
        assert_eq!(
            get_engine_choice(&r.store, empty).unwrap().preset_id,
            Some(preset_named(&r, "Precise").id.0)
        );
    }

    #[tokio::test]
    async fn a_switch_is_refused_while_a_reply_is_streaming() {
        let r = rig(4096);
        r.engine.push_reply("a").push_reply("T");
        let first = r.send(None, None, "hi").await.unwrap();
        let c = first.conversation_id;
        r.engine.push_reply("b");
        let p = send_message(
            &r.store,
            &r.engine,
            &r.streams,
            Some(c),
            Some(leaf_of(&r, c)),
            "more",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let leaf = leaf_of(&r, c);
        let err = switch(&r, c, "Precise").unwrap_err();
        assert!(matches!(err, AppError::Busy), "{err:?}");
        assert!(err.to_string().contains("reply"));
        assert_eq!(leaf_of(&r, c), leaf);
        assert_eq!(get_engine_choice(&r.store, c).unwrap().preset_id, None);
        r.run(p).await;
        switch(&r, c, "Precise").unwrap();
    }

    #[tokio::test]
    async fn send_right_after_a_switch_works() {
        let r = rig(4096);
        r.engine.push_reply("a").push_reply("T");
        let first = r.send(None, None, "hi").await.unwrap();
        let c = first.conversation_id;
        switch(&r, c, "Precise").unwrap();
        let marker = leaf_of(&r, c);
        assert!(get_message(&r.store, marker).unwrap().marker.is_some());
        r.engine.push_reply("b");
        let second = r.send(Some(c), Some(marker), "next").await.unwrap();
        let a = get_message(&r.store, second.assistant_message_id).unwrap();
        assert_eq!(
            (a.status, a.content.as_str()),
            (MessageStatus::Complete, "b")
        );
        let u = get_message(&r.store, second.user_message_id).unwrap();
        assert_eq!(u.parent_id, Some(marker));
        // The model reads the conversation, never the note.
        let req = r.engine.requests().last().unwrap().clone();
        assert!(req.messages.iter().all(|m| m.content != MARKER_CONTENT));
        let roles: Vec<_> = req.messages.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            vec![Role::System, Role::User, Role::Assistant, Role::User]
        );
    }

    #[tokio::test]
    async fn regenerate_right_after_a_switch_works() {
        let r = rig(4096);
        r.engine.push_reply("one").push_reply("T");
        let first = r.send(None, None, "q").await.unwrap();
        let c = first.conversation_id;
        switch(&r, c, "Creative").unwrap();
        let marker = leaf_of(&r, c);
        // Asked about the note at the end of the page: the reply above it is
        // written again, with the preset now in force.
        r.engine.push_reply("two");
        let p = regenerate(&r.store, &r.engine, &r.streams, marker)
            .await
            .unwrap();
        let second = p.result;
        r.run(p).await;
        assert_eq!(second.user_message_id, first.user_message_id);
        let info = tree::siblings(&r.store, second.assistant_message_id).unwrap();
        assert_eq!((info.index, info.count), (1, 2));
        assert_eq!(r.engine.requests().last().unwrap().temperature, 1.0);
        // Asked about the reply itself, with the note still below it, also works.
        r.engine.push_reply("three");
        let p = regenerate(&r.store, &r.engine, &r.streams, first.assistant_message_id)
            .await
            .unwrap();
        r.run(p).await;

        // With no reply above the note there is nothing to write again, and
        // that is said plainly.
        let c2 = create_conversation(&r.store, DEFAULT_TITLE, None, None).unwrap();
        let u2 = insert_message(&r.store, NewMessage::user(c2, None, "unanswered")).unwrap();
        set_active_leaf(&r.store, c2, u2).unwrap();
        let m2 = insert_switch_marker(
            &r.store,
            c2,
            &SwitchMarker {
                switch: "preset".into(),
                to: "Precise".into(),
                place: "local".into(),
            },
        )
        .unwrap()
        .unwrap();
        let err = regenerate(&r.store, &r.engine, &r.streams, m2)
            .await
            .err()
            .unwrap();
        assert!(matches!(err, AppError::Invalid(_)), "{err:?}");
        assert!(!r.streams.is_active(c2));
    }

    #[tokio::test]
    async fn edit_right_after_a_switch_works() {
        let r = rig(4096);
        r.engine.push_reply("one").push_reply("T");
        let first = r.send(None, None, "q1").await.unwrap();
        let c = first.conversation_id;
        switch(&r, c, "Precise").unwrap();
        let marker = leaf_of(&r, c);
        r.engine.push_reply("two");
        let second = r.send(Some(c), Some(marker), "q2").await.unwrap();
        // Edit the message that sits directly under the note.
        r.engine.push_reply("three");
        let p = edit_message(
            &r.store,
            &r.engine,
            &r.streams,
            second.user_message_id,
            "q2 better",
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let third = p.result;
        r.run(p).await;
        let u = get_message(&r.store, third.user_message_id).unwrap();
        assert_eq!(u.parent_id, Some(marker));
        let info = tree::siblings(&r.store, third.user_message_id).unwrap();
        assert_eq!((info.index, info.count), (1, 2));
        let req = r.engine.requests().last().unwrap().clone();
        assert!(req.messages.iter().any(|m| m.content == "q2 better"));
        assert!(req.messages.iter().all(|m| m.content != "q2"));
        assert!(req.messages.iter().all(|m| m.content != MARKER_CONTENT));
        // The new reply carries on from the edit.
        let a = get_message(&r.store, third.assistant_message_id).unwrap();
        assert_eq!(a.content, "three");
    }

    #[tokio::test]
    async fn thinking_request_carries_a_budget() {
        let r = rig(2048);
        r.engine.push_reply("ok");
        r.send_thinking(None, None, "hard question").await.unwrap();
        let req = r.engine.requests()[0].clone();
        assert_eq!(req.thinking_budget, Some(thinking_budget(req.max_tokens)));
        assert!(
            req.max_tokens > 512,
            "more than the normal quarter: {}",
            req.max_tokens
        );

        // A plain send afterwards does not think.
        r.engine.push_reply("plain");
        r.send(None, None, "easy question").await.unwrap();
        assert_eq!(r.engine.requests().last().unwrap().thinking_budget, None);
    }

    #[tokio::test]
    async fn thinking_is_streamed_then_saved() {
        let r = rig(4096);
        r.engine.push_script(vec![
            StreamEvent::Thinking("a".into()),
            StreamEvent::Thinking("b".into()),
            StreamEvent::Token("Hi".into()),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let res = r.send_thinking(None, None, "think").await.unwrap();
        let kinds = r.kinds(res.assistant_message_id);
        assert_eq!(
            &kinds[..3],
            &[
                StreamKind::Thinking,
                StreamKind::Thinking,
                StreamKind::Token
            ]
        );
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.reasoning.as_deref(), Some("ab"));
        assert!(a.thought_ms.is_some());
        assert_eq!(a.content, "Hi");
        assert_eq!(a.status, MessageStatus::Complete);
    }

    #[tokio::test]
    async fn stopping_while_thinking_keeps_the_thinking() {
        let r = rig(4096);
        let script: Vec<StreamEvent> = (0..50)
            .map(|_| StreamEvent::Thinking("t ".into()))
            .collect();
        r.engine.push_script(script);
        r.engine.set_delay(Some(Duration::from_millis(10)));
        let p = send_message(
            &r.store,
            &r.engine,
            &r.streams,
            None,
            None,
            "go",
            &[],
            true,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let res = p.result;
        let stopper = async {
            loop {
                let n = r
                    .events()
                    .iter()
                    .filter(|e| e.kind == StreamKind::Thinking)
                    .count();
                if n >= 3 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            stop_generation(&r.streams, res.assistant_message_id);
        };
        let (out, ()) = tokio::join!(r.run(p), stopper);
        assert_eq!(out.status, MessageStatus::Stopped);
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Stopped);
        assert_eq!(a.content, "");
        let reasoning = a.reasoning.clone().unwrap();
        assert!(reasoning.starts_with("t t t "), "{reasoning:?}");

        // The thinking is never sent back to the model.
        r.engine.set_delay(None);
        r.engine.push_reply("next");
        r.send(
            Some(res.conversation_id),
            Some(res.assistant_message_id),
            "again",
        )
        .await
        .unwrap();
        let req = r.engine.requests().last().unwrap().clone();
        assert!(
            req.messages.iter().all(|m| !m.content.contains("t t t")),
            "{:?}",
            req.messages
        );
    }

    #[tokio::test]
    async fn a_failure_while_thinking_keeps_the_thinking() {
        let r = rig(4096);
        r.engine.push_script(vec![
            StreamEvent::Thinking("a".into()),
            StreamEvent::Error("gone".into()),
        ]);
        let res = r.send_thinking(None, None, "question").await.unwrap();
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.status, MessageStatus::Error);
        assert_eq!(a.reasoning.as_deref(), Some("a"));
        assert!(
            r.kinds(res.assistant_message_id)
                .contains(&StreamKind::Error)
        );
    }

    #[tokio::test]
    async fn a_model_that_does_not_think_saves_no_thinking() {
        let r = rig(4096);
        r.engine.push_reply("plain");
        let res = r.send_thinking(None, None, "question").await.unwrap();
        let a = get_message(&r.store, res.assistant_message_id).unwrap();
        assert_eq!(a.reasoning, None);
        assert_eq!(a.thought_ms, None);
        assert_eq!(a.content, "plain");
    }

    #[tokio::test]
    async fn write_again_repeats_the_thinking_choice() {
        let r = rig(4096);
        r.engine.push_script(vec![
            StreamEvent::Thinking("x".into()),
            StreamEvent::Token("A".into()),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let thought = r.send_thinking(None, None, "q").await.unwrap();

        r.engine.push_reply("B");
        let p = regenerate(
            &r.store,
            &r.engine,
            &r.streams,
            thought.assistant_message_id,
        )
        .await
        .unwrap();
        r.run(p).await;
        let req = r.engine.requests().last().unwrap().clone();
        assert!(matches!(req.thinking_budget, Some(n) if n > 0), "{req:?}");

        // A plain reply stays plain when written again.
        r.engine.push_reply("plain");
        let plain = r.send(None, None, "p").await.unwrap();
        r.engine.push_reply("plain again");
        let p = regenerate(&r.store, &r.engine, &r.streams, plain.assistant_message_id)
            .await
            .unwrap();
        r.run(p).await;
        assert_eq!(r.engine.requests().last().unwrap().thinking_budget, None);
    }

    #[tokio::test]
    async fn edit_never_thinks() {
        let r = rig(4096);
        r.engine.push_script(vec![
            StreamEvent::Thinking("x".into()),
            StreamEvent::Token("A".into()),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let thought = r.send_thinking(None, None, "q").await.unwrap();
        r.engine.push_reply("edited answer");
        let p = edit_message(
            &r.store,
            &r.engine,
            &r.streams,
            thought.user_message_id,
            "q edited",
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        r.run(p).await;
        assert_eq!(r.engine.requests().last().unwrap().thinking_budget, None);
    }
}
