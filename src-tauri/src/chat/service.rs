//! Sending messages, streaming replies and reading threads.
//!
//! Everything here takes `&Store` and `&dyn Engine`, so it runs in tests
//! without Tauri. The Tauri commands (`commands::chat`) only unwrap app state,
//! call these functions and forward `ChatStream` events to the webview.
//!
//! A send happens in two steps:
//! 1. `send_message` / `regenerate` / `edit_message` check memory, condense
//!    if needed and insert the messages (the reply as `Streaming`). They
//!    return a `PreparedReply` holding the ids and the request.
//! 2. `run_reply` streams the reply, saves it every `FLUSH_EVERY`, sets the
//!    final status and, after the first finished reply, names the conversation.
//!
//! Memory check order (ruling R4): the EXISTING branch is measured first and
//! the new text is counted on its own; a message that can never fit is refused
//! before anything is written. Condensing happens at most once per send.

use crate::chat::attachments::{self, Files, PageRoom};
use crate::chat::canvas;
use crate::chat::memory::{self, MemoryState, MemoryUsage};
use crate::chat::titles::{self, DEFAULT_TITLE};
use crate::chat::{about_suggest, prompt, tree};
use crate::commands::settings;
use crate::engine::{
    ChatMessage, ChatRequest, Engine, EngineSource, MSG_INTERRUPTED, Role, StreamEvent, ToolCall,
};
use crate::error::{AppError, Result};
use crate::mcp;
use crate::net::NetDoor;
use crate::store::Store;
use crate::store::about;
use crate::store::canvas as canvas_store;
use crate::store::conversations::{
    self, AttachmentRef, ConversationId, Message, MessageId, MessageStatus, NewAttachment,
    NewMessage, Source, SourceRef, SwitchMarker,
};
use crate::store::presets::{self, Preset};
use crate::store::projects::{self, ProjectId};
use crate::tools::{self, ToolContext, ToolUse};
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// System prompt used when a preset's own prompt is empty. Deliberately plain
/// and short, and it does not name the app.
pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a helpful assistant. Answer clearly and plainly.";
/// How often a reply being written is saved. If the app closes mid-reply, at
/// most this much text is lost; on the next launch the message reads "interrupted".
pub const FLUSH_EVERY: Duration = Duration::from_millis(250);
/// Sampling used when a preset leaves temperature or top P empty.
pub const REPLY_TEMPERATURE: f32 = 0.7;
pub const REPLY_TOP_P: f32 = 0.9;
/// Said when a condensation kept only the names of attached files.
pub const MSG_FILES_TRIMMED: &str =
    "File contents in the condensed part were too long to keep; only their names were kept.";
pub const MSG_NOTHING_TO_REGENERATE: &str =
    "There is no reply to write again yet. Send a message first.";
pub const MSG_EMPTY: &str = "Write a message first.";
/// Said when a picture is sent to a model that cannot see pictures.
pub const MSG_CANT_SEE: &str =
    "This page's model can't see pictures. Remove the picture, or switch to a model that can.";
/// A first message sent to a page that already has one (the view was out of date).
pub const MSG_STALE_PAGE: &str =
    "This page changed since it was opened. Open it again, then send your message.";
/// How many rounds in one reply may run tools before the model must answer.
const MAX_TOOL_ROUNDS: usize = 4;
/// Tokens reserved for the chat template's tool preamble.
const TOOL_PREAMBLE_TOKENS: u32 = 200;
/// A tool round needs at least this much room left in the context.
const MIN_ROUND_ROOM: u32 = 64;
/// Said when a reply cannot continue using tools for lack of room.
pub const MSG_TOOLS_FULL: &str = "This page ran out of memory while using tools. Start a new page.";
/// Said when the connections' tool definitions are too big to send with a reply.
pub const MSG_CONNECTIONS_TOO_BIG: &str = "Your connections' tools are too big for this model's memory. Turn some off in Settings → Connections.";
/// A connection tool's output is cut to this many characters, like built-in tools.
const MAX_CONNECTION_OUTPUT_CHARS: usize = 12_000;
pub const WEB_SYSTEM_LINE: &str =
    "The person turned on web search for this message: search before answering.";
pub const MSG_NO_WEB: &str = "This model can't search the web.";
pub const MAX_WEB_CALLS_PER_ROUND: usize = 3;
/// The result kept for a tool that was still running when the reply was stopped.
const MSG_TOOL_STOPPED: &str =
    "The reply was stopped while this was running. It may still have finished.";
/// Added to the last tool result before the round that has no tools.
const NO_MORE_TOOLS: &str = "\n\n[No more tools can be used in this reply. Answer now with what you have, and say plainly if something could not be found.]";
pub const MSG_TOO_MANY_WEB: &str = "Too many web requests at once; use the results you have.";

/// Ids of the messages a send created (or, for `regenerate`, reused).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SendResult {
    pub conversation_id: ConversationId,
    pub user_message_id: MessageId,
    pub assistant_message_id: MessageId,
}

/// What a `ChatStream` event reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    /// `text` is the next piece of the reply.
    Token,
    /// `text` is the next piece of the model's thinking.
    Thinking,
    /// A tool was used; `text` is the ToolUse as JSON. Comes between tokens.
    Tool,
    /// A connection tool wants to run; `text` is JSON {callId, server, tool, arguments}. Answer with answer_tool_ask.
    ToolAsk,
    /// The reply is complete.
    Done,
    /// The user stopped the reply; the partial text is kept.
    Stopped,
    /// The reply failed; `text` is a plain message. Partial text is kept.
    Error,
    /// Older messages were condensed before sending; `text` is the summary.
    Condensed,
    /// Memory is (nearly) full and condensing could not make room; `text`
    /// says so. The message is still sent and nothing is cut.
    Warning,
    /// The conversation got its title; `text` is the title.
    Title,
    /// A fact about the person worth remembering; `text` is the fact. Comes
    /// after `done` (and after `title`).
    About,
    /// The reply was put into the page's canvas. Comes right after `done`.
    Canvas,
}

/// Payload of the `chat://stream` event. Every event of one reply carries
/// that reply's id. A reply ends with exactly one `done`, `stopped` or
/// `error`; `condensed` / `warning` come before the first `token` (and so do
/// the `thinking` events), `tool` events come between tokens, `canvas` (if
/// any) comes right after `done`, then `title` (if any), then `about` (if
/// any).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ChatStream {
    pub assistant_message_id: MessageId,
    pub kind: StreamKind,
    pub text: Option<String>,
    /// On `done` only: the engine stopped the reply at its length limit
    /// (`max_tokens`) rather than because it was finished.
    pub length_limited: bool,
}

impl ChatStream {
    fn new(id: MessageId, kind: StreamKind, text: Option<String>) -> Self {
        Self {
            assistant_message_id: id,
            kind,
            text,
            length_limited: false,
        }
    }
}

/// The longest reply allowed for a prompt of `prompt_tokens` in a context of
/// `context` tokens: the room left, but never more than the reply reserve the
/// memory check holds back (ruling R12), and at least 16.
pub fn reply_max_tokens(context: u32, prompt_tokens: u32) -> u32 {
    context
        .saturating_sub(prompt_tokens)
        .min(memory::reply_reserve(context))
        .max(16)
}

/// The longest reply when the model thinks first: up to half the context
/// (or the room left, if less), never less than `reply_max_tokens`.
pub fn thought_reply_max_tokens(context: u32, prompt_tokens: u32) -> u32 {
    reply_max_tokens(context, prompt_tokens)
        .max((context / 2).min(context.saturating_sub(prompt_tokens)))
}

/// The share of a thought reply's `max_tokens` the thinking may use: 60%.
pub fn thinking_budget(max_tokens: u32) -> u32 {
    max_tokens * 6 / 10
}

/// How many characters of folder excerpts may be sent with one message: a
/// quarter of the context (at most 1500) times 3.5.
pub fn excerpt_budget_chars(context_size: u32) -> usize {
    ((context_size / 4).min(1500) as f64 * 3.5) as usize
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ThreadMessage {
    pub message: Message,
    pub siblings: tree::SiblingInfo,
    /// Files sent with this message (names and sizes, never their text).
    pub attachments: Vec<AttachmentRef>,
    /// Folder excerpts sent with this user message (where they came from,
    /// never their text). Empty for other messages.
    pub sources: Vec<SourceRef>,
    /// This reply rewrote the page's canvas; show a short line instead of its text.
    pub canvas: bool,
    /// Set when this row is a note that the model was switched here. Draw it
    /// as a quiet line from this data, not from `message.content`.
    pub marker: Option<SwitchMarker>,
}

/// A condensation on this branch: the summary replaces every message up to
/// and including `after_message_id` in what the model reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CondensationMark {
    pub after_message_id: MessageId,
    pub summary: String,
}

/// How full the model's memory is for this branch. `capacity` is the part of
/// the context a prompt may use (the reply reserve is already taken off), so
/// `used / capacity` is the "memory used" share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MemoryView {
    pub used: u32,
    pub capacity: u32,
    pub state: MemoryState,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub conversation_id: ConversationId,
    pub title: String,
    /// Last message of the branch shown, `None` for an empty conversation.
    pub leaf_id: Option<MessageId>,
    /// Root to leaf.
    pub messages: Vec<ThreadMessage>,
    pub condensations: Vec<CondensationMark>,
    /// `None` when no model is running, so memory cannot be measured.
    pub memory: Option<MemoryView>,
}

struct Slot {
    reply: Option<MessageId>,
    cancel: CancellationToken,
    /// The loaded engine (its router generation) this page took while
    /// holding the slot. The router never swaps that engine out from under it.
    engine: Option<u64>,
}

/// Said when a message is sent while all data is being deleted.
pub const MSG_DELETING: &str =
    "Your data is being deleted. Wait until that has finished, then try again.";

/// The stream slot a blind comparison reserves. Real page ids are positive,
/// so it never collides with a page, and a second comparison started while
/// one runs gets `AppError::Busy`. It counts as a writer for the engine
/// router like a page does (the engine it took is never stopped under it),
/// and delete all data stops and waits for it like a page's reply. It is
/// not a page: a reader that looks a slot key up as a page must skip it.
pub const COMPARE_SLOT: ConversationId = ConversationId(-1);

/// Replies being written, at most one per conversation (plus at most one
/// comparison, under `COMPARE_SLOT`).
#[derive(Default)]
pub struct ActiveStreams {
    inner: Mutex<HashMap<ConversationId, Slot>>,
    /// Set while delete all data runs: no new reply may start, and a reply
    /// that finishes meanwhile does not touch the database again.
    deleting: AtomicBool,
    /// Set just before an update's installer starts and closes the app: no
    /// new reply, comparison or delete may start.
    closing: AtomicBool,
}

/// Refusal while an update's installer is about to close the app.
pub const MSG_CLOSING: &str = "Nart is installing an update and will open again in a moment.";

/// Held while delete all data runs; sending is refused until it drops.
pub struct DeleteGuard {
    streams: Arc<ActiveStreams>,
}

impl Drop for DeleteGuard {
    fn drop(&mut self) {
        self.streams.deleting.store(false, Ordering::SeqCst);
    }
}

impl ActiveStreams {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ConversationId, Slot>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts a delete: from now on no reply can start. `None` when one is
    /// already under way.
    pub fn begin_delete(self: &Arc<Self>) -> Option<DeleteGuard> {
        if self.is_closing() {
            return None;
        }
        (!self.deleting.swap(true, Ordering::SeqCst)).then(|| DeleteGuard {
            streams: self.clone(),
        })
    }

    pub fn is_deleting(&self) -> bool {
        self.deleting.load(Ordering::SeqCst)
    }

    /// From now on no reply, comparison or delete may start (an update is
    /// about to close the app). Taken under the slot lock, so a reply that
    /// reserved just before is still seen by `active_conversations`.
    pub fn set_closing(&self, closing: bool) {
        let _map = self.lock();
        self.closing.store(closing, Ordering::SeqCst);
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    /// Claims `c` for one reply. `AppError::Busy` if a reply is already
    /// being prepared or written there. The claim ends when the guard drops.
    pub(crate) fn reserve(self: &Arc<Self>, c: ConversationId) -> Result<StreamGuard> {
        let mut map = self.lock();
        if self.is_deleting() {
            return Err(AppError::Invalid(MSG_DELETING.into()));
        }
        if self.is_closing() {
            return Err(AppError::Invalid(MSG_CLOSING.into()));
        }
        if map.contains_key(&c) {
            return Err(AppError::Busy);
        }
        let cancel = CancellationToken::new();
        map.insert(
            c,
            Slot {
                reply: None,
                cancel: cancel.clone(),
                engine: None,
            },
        );
        Ok(StreamGuard {
            streams: self.clone(),
            conversation: c,
            cancel,
        })
    }

    fn attach(&self, c: ConversationId, reply: MessageId) {
        if let Some(slot) = self.lock().get_mut(&c) {
            slot.reply = Some(reply);
        }
    }

    /// Records that `c` (if it holds its slot) took the engine of router
    /// generation `generation`. A page without a slot is not recorded.
    pub(crate) fn mark_engine(&self, c: ConversationId, generation: u64) {
        if let Some(slot) = self.lock().get_mut(&c) {
            slot.engine = Some(generation);
        }
    }

    /// The slots other than `except` that hold the engine of generation
    /// `generation` (pages, and `COMPARE_SLOT`): that engine must not be
    /// stopped while any does, and a refusal can say which kind of writer
    /// holds it.
    pub(crate) fn engine_users(
        &self,
        generation: u64,
        except: Option<ConversationId>,
    ) -> Vec<ConversationId> {
        self.lock()
            .iter()
            .filter(|(c, s)| Some(**c) != except && s.engine == Some(generation))
            .map(|(c, _)| *c)
            .collect()
    }

    /// Whether the only thing being written is a comparison (no page reply).
    pub fn only_comparison(&self) -> bool {
        let map = self.lock();
        !map.is_empty() && map.keys().all(|c| *c == COMPARE_SLOT)
    }

    /// Stops the reply `reply` if it is being written. Returns whether it was.
    pub fn stop(&self, reply: MessageId) -> bool {
        let map = self.lock();
        match map.values().find(|s| s.reply == Some(reply)) {
            Some(slot) => {
                slot.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Asks whatever holds slot `c` to stop, by its key rather than its
    /// reply: `stop` finds a page's reply by message id, but a comparison
    /// (`COMPARE_SLOT`) has no reply id, so a command that kept no handle
    /// stops it here. Returns whether the slot was held.
    pub fn stop_slot(&self, c: ConversationId) -> bool {
        match self.lock().get(&c) {
            Some(slot) => {
                slot.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Whether a reply is being prepared or written in `c`.
    pub fn is_active(&self, c: ConversationId) -> bool {
        self.lock().contains_key(&c)
    }

    /// The pages that have a reply being prepared or written.
    pub fn active_conversations(&self) -> Vec<ConversationId> {
        self.lock().keys().copied().collect()
    }

    /// Asks every reply being prepared or written to stop. Each keeps the
    /// text written so far and ends as "stopped".
    pub fn stop_all(&self) {
        for slot in self.lock().values() {
            slot.cancel.cancel();
        }
    }

    /// Whether no reply is being prepared or written anywhere.
    pub fn is_idle(&self) -> bool {
        self.lock().is_empty()
    }

    /// Waits until every reply has finished and saved, for at most `limit`.
    /// Returns whether they all did.
    pub async fn wait_idle(&self, limit: Duration) -> bool {
        let start = Instant::now();
        while !self.is_idle() {
            if start.elapsed() >= limit {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        true
    }
}

/// Holds a conversation's slot in `ActiveStreams`; removes it when dropped,
/// on every exit path.
pub struct StreamGuard {
    streams: Arc<ActiveStreams>,
    conversation: ConversationId,
    /// Cancelled when the holder is asked to stop (`stop`, `stop_slot`,
    /// `stop_all`).
    pub(crate) cancel: CancellationToken,
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.streams.lock().remove(&self.conversation);
    }
}

/// What the reply loop needs to run tools: the definitions sent to the model,
/// their token overhead, the page's folder project (if any), and the preset's
/// reply-length cap (reapplied every round).
struct ToolPlan {
    definitions: Value,
    overhead: u32,
    folder_project: Option<ProjectId>,
    preset_max: Option<u32>,
    /// The connection tools offered this reply, when any fit and were added.
    connections: Option<(Arc<mcp::Manager>, HashMap<String, mcp::tools::ConnTool>)>,
    /// Whether the usual tools are included.
    normal: bool,
    /// The seeded allow-list of URLs on a Web reply.
    web: Option<HashSet<String>>,
}

/// A reply that is saved as `Streaming` and ready to be written by `run_reply`.
pub struct PreparedReply {
    pub result: SendResult,
    /// The engine that answers the page; the reply is written with it.
    engine: Arc<dyn Engine>,
    request: ChatRequest,
    notices: Vec<(StreamKind, String)>,
    guard: StreamGuard,
    /// The user's text, when the conversation still has the default title.
    title_source: Option<String>,
    /// The prompt token count before tools overhead, for the tool loop fallback.
    prompt_tokens: u32,
    /// Present when tools are on for this reply.
    tools: Option<ToolPlan>,
    /// The message being answered carries the page's canvas.
    pub canvas: bool,
    /// The network door for Web replies; set by the command after preparing.
    door: Option<Arc<NetDoor>>,
}

impl PreparedReply {
    /// The longest reply the request allows (`reply_max_tokens`).
    pub fn max_tokens(&self) -> u32 {
        self.request.max_tokens
    }

    /// Gives the reply the network door its web tools use.
    pub fn attach_door(&mut self, door: Arc<NetDoor>) {
        self.door = Some(door);
    }

    /// Adds the ready connections' tool definitions to the request, keeping
    /// the reply within the model's memory. Does nothing when tools are off or
    /// there are no connection tools.
    pub fn add_connections(&mut self, store: &Store, conns: &Arc<mcp::Manager>) {
        let defs = conns.definitions(store);
        self.add_connection_defs(defs, conns);
    }

    fn add_connection_defs(&mut self, defs: mcp::tools::ConnDefs, conns: &Arc<mcp::Manager>) {
        let Some(plan) = self.tools.as_mut() else {
            return;
        };
        if !plan.normal || defs.definitions.is_empty() {
            return;
        }
        let ctx = self.engine.context_size();
        let extra = mcp::tools::tokens_estimate(defs.chars);
        let needed = self
            .prompt_tokens
            .saturating_add(plan.overhead)
            .saturating_add(extra);
        if extra > ctx / 3 || ctx.saturating_sub(needed) < 2 * MIN_ROUND_ROOM {
            self.notices
                .push((StreamKind::Warning, MSG_CONNECTIONS_TOO_BIG.to_string()));
            return;
        }
        if let Some(Value::Array(tools)) = self.request.tools.as_mut() {
            tools.extend(defs.definitions);
        }
        plan.overhead = plan.overhead.saturating_add(extra);
        plan.connections = Some((Arc::clone(conns), defs.names));
        let prompt_tokens = self.prompt_tokens.saturating_add(plan.overhead);
        let think = self.request.thinking_budget.is_some();
        let mut max_tokens = if think {
            thought_reply_max_tokens(ctx, prompt_tokens)
        } else {
            reply_max_tokens(ctx, prompt_tokens)
        };
        if let Some(m) = plan.preset_max {
            max_tokens = max_tokens.min(m).max(16);
        }
        self.request.max_tokens = max_tokens;
        if think {
            self.request.thinking_budget = Some(thinking_budget(max_tokens));
        }
    }
}

/// How a reply ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyOutcome {
    pub status: MessageStatus,
    pub content: String,
}

/// Plain warning for a send that goes ahead with memory nearly full.
fn condense_warning(reason: &AppError) -> String {
    match reason {
        AppError::CannotCondense(r) => format!("Memory is almost full. {r}"),
        _ => "Memory is almost full and older messages could not be condensed. This message is sent in full; if the model cannot read it all, start a new page.".to_string(),
    }
}

/// The system prompt a preset gives its pages: its own text, or the default
/// when that is empty.
pub fn system_prompt_of(preset: &Preset) -> &str {
    if preset.system_prompt.trim().is_empty() {
        DEFAULT_SYSTEM_PROMPT
    } else {
        &preset.system_prompt
    }
}

/// The system prompt a page gets: its preset's (see `system_prompt_of`); then,
/// when the page is in a project with instructions, a blank line and
/// `projects::prompt_block`; then, when "About you" is on and has facts, a
/// blank line and `about::prompt_block`.
pub fn system_for(store: &Store, preset: &Preset, project: Option<ProjectId>) -> String {
    let mut out = system_prompt_of(preset).to_string();
    let blocks = [
        project.and_then(|p| projects::prompt_block(store, p)),
        about::prompt_block(store),
    ];
    for block in blocks.into_iter().flatten() {
        out.push_str("\n\n");
        out.push_str(&block);
    }
    out
}

/// The project a saved page belongs to (`None` for no page, or no project).
fn page_project(store: &Store, conversation: Option<ConversationId>) -> Option<ProjectId> {
    conversation.and_then(|c| conversations::project_of(store, c).ok().flatten())
}

fn free(usage: &MemoryUsage) -> u32 {
    usage.usable().saturating_sub(usage.used)
}

/// The messages already on the branch ending at `base` (none for a first message).
fn existing_path(store: &Store, base: Option<MessageId>) -> Result<Vec<Message>> {
    match base {
        Some(id) => tree::path_to(store, id),
        None => Ok(Vec::new()),
    }
}

fn scan_urls(text: &str, out: &mut HashSet<String>) {
    let mut i = 0;
    while let Some(rel) = text[i..].find("http") {
        let start = i + rel;
        let tail = &text[start..];
        if !(tail.starts_with("http://") || tail.starts_with("https://")) {
            i = start + 4;
            continue;
        }
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let raw = tail[..end].trim_end_matches(|c: char| ".,;:!?)]}>'\"".contains(c));
        if let Some(url) = tools::web::normalize_url(raw) {
            out.insert(url);
        }
        i = start + end;
    }
}

/// The URLs a Web reply may open: every URL in the branch's user messages,
/// and every URL in earlier `web_search` outputs on the branch.
pub(crate) fn allowed_urls(path: &[Message]) -> HashSet<String> {
    let mut out = HashSet::new();
    for m in path {
        if m.role == Role::User {
            scan_urls(&m.content, &mut out);
        }
        for u in &m.tool_uses {
            if u.name == "web_search" {
                scan_urls(&u.output, &mut out);
            }
        }
    }
    out
}

async fn measure_branch(
    store: &Store,
    engine: &dyn Engine,
    conversation: Option<ConversationId>,
    base: Option<MessageId>,
    system: &str,
) -> Result<MemoryUsage> {
    let path = existing_path(store, base)?;
    let files = attachments::files_for(store, &path)?;
    let conds = match conversation {
        Some(c) => conversations::condensations_for(store, c)?,
        None => Vec::new(),
    };
    memory::measure(
        engine,
        &prompt::assemble(&path, &conds, system, &files, None),
    )
    .await
}

/// Room on the branch ending at `base`: tokens free now, and the most one
/// message can ever be (the usable window; `memory::check` refuses above it
/// and condenses between the two).
pub(crate) async fn page_room(
    store: &Store,
    engine: &dyn Engine,
    conversation: Option<ConversationId>,
    base: Option<MessageId>,
) -> Result<PageRoom> {
    if let (Some(c), Some(b)) = (conversation, base)
        && conversations::get_message(store, b)?.conversation_id != c
    {
        return Err(AppError::Invalid(
            "That message is on a different page. Open its page and try again.".into(),
        ));
    }
    let preset = presets::for_page(store, conversation)?;
    let usage = measure_branch(
        store,
        engine,
        conversation,
        base,
        &system_for(store, &preset, page_project(store, conversation)),
    )
    .await?;
    Ok(PageRoom {
        room: free(&usage),
        limit: usage.usable(),
    })
}

/// What is being replied to.
enum Ask {
    /// A new user message `text` under `parent` (`None`: a first message, or
    /// an edit of the first message).
    New {
        conversation: Option<ConversationId>,
        parent: Option<MessageId>,
        text: String,
        attachments: Vec<NewAttachment>,
        think: bool,
        web: bool,
        /// The folder excerpts found for this message, sent with it and saved.
        sources: Vec<Source>,
        /// The project a page created by this send goes in (ignored when
        /// `conversation` is set: the page keeps its own).
        project: Option<ProjectId>,
    },
    /// Another reply to this existing user message.
    Again {
        user: Message,
        think: bool,
        web: bool,
    },
}

/// Memory check, condensing, inserts and the reply request (see module docs).
async fn prepare(
    store: &Store,
    engines: &dyn EngineSource,
    streams: &Arc<ActiveStreams>,
    ask: Ask,
) -> Result<PreparedReply> {
    let (conversation, base, think, web, new_project) = match &ask {
        Ask::New {
            conversation,
            parent,
            think,
            web,
            project,
            ..
        } => (*conversation, *parent, *think, *web, *project),
        Ask::Again { user, think, web } => (
            Some(user.conversation_id),
            Some(user.id),
            *think,
            *web,
            None,
        ),
    };
    let project = match conversation {
        Some(_) => page_project(store, conversation),
        None => new_project,
    };
    // A new page has no slot to claim yet, so the delete flag is checked first.
    if streams.is_deleting() {
        return Err(AppError::Invalid(MSG_DELETING.into()));
    }
    // One reply per conversation, claimed before anything else happens.
    let mut guard = match conversation {
        Some(c) => Some(streams.reserve(c)?),
        None => None,
    };
    // The page's own model, taken with its slot held (a new page: the default).
    let first = engines.engine_for(conversation).await?;
    let engine: &dyn Engine = &*first;
    if let Ask::New { attachments, .. } = &ask
        && attachments.iter().any(|a| a.picture.is_some())
        && !engine.sees_pictures()
    {
        return Err(AppError::Invalid(MSG_CANT_SEE.into()));
    }
    let engine_uses_tools = engine.uses_tools().await;
    if web && !engine_uses_tools {
        return Err(AppError::Invalid(MSG_NO_WEB.into()));
    }

    // The excerpts sent with this message: fitted for a new one, reused as
    // saved (already fitted) when writing another reply.
    let sources = match &ask {
        Ask::New { sources, .. } => {
            prompt::fit_excerpts(sources, excerpt_budget_chars(engine.context_size()))
        }
        Ask::Again { user, .. } => conversations::sources_of(store, user.id)?,
    };
    // The message as the model will read it: its files, then its excerpts,
    // then the text. Used only to count the new message on its own (R4).
    let new_text = match &ask {
        Ask::New {
            text, attachments, ..
        } => Some(prompt::with_excerpts(
            &attachments::with_new_files(text, attachments),
            &sources,
        )),
        Ask::Again { .. } => None,
    };

    // The page's preset gives its system prompt and sampling. A page not
    // created yet uses Balanced.
    let preset = presets::for_page(store, conversation)?;
    let mut system = system_for(store, &preset, project);
    if web {
        system = if system.trim().is_empty() {
            WEB_SYSTEM_LINE.to_string()
        } else {
            format!("{system}\n\n{WEB_SYSTEM_LINE}")
        };
    }
    let canvas_on = match &ask {
        Ask::New { attachments, .. } => attachments
            .iter()
            .any(|a| canvas::is_canvas_file(&a.filename)),
        Ask::Again { user, .. } => conversations::attachments_for(store, user.id)?
            .iter()
            .any(|a| canvas::is_canvas_file(&a.filename)),
    };
    if canvas_on {
        system = if system.trim().is_empty() {
            canvas::CANVAS_SYSTEM_LINE.to_string()
        } else {
            format!("{system}\n\n{}", canvas::CANVAS_SYSTEM_LINE)
        };
    }
    // Tools are on when the setting is on and the model supports them. The
    // folder tools are only offered on a page whose project has an indexed folder.
    let folder_project = project
        .and_then(|id| projects::get(store, id).ok())
        .filter(|p| p.folder.is_some() && p.indexed_at.is_some())
        .map(|p| p.id);
    let normal = settings::tools_enabled(store) && engine_uses_tools;
    let tools_on = normal || web;
    let mut tool_plan = if tools_on {
        let mut definitions = if normal {
            tools::definitions(folder_project.is_some())
        } else {
            Value::Array(Vec::new())
        };
        if web
            && let (Value::Array(list), Value::Array(extra)) =
                (&mut definitions, tools::web::definitions())
        {
            list.extend(extra);
        }
        let overhead = engine
            .count_tokens(&definitions.to_string())
            .await?
            .saturating_add(TOOL_PREAMBLE_TOKENS);
        Some(ToolPlan {
            definitions,
            overhead,
            folder_project,
            preset_max: preset.max_tokens,
            connections: None,
            normal,
            web: None,
        })
    } else {
        None
    };
    let overhead = tool_plan.as_ref().map_or(0, |p| p.overhead);
    // R4: measure what is already there, count the new message (text and
    // files, as written into the prompt) on its own.
    let usage = measure_branch(store, engine, conversation, base, &system).await?;
    let new_picture_tokens = match &ask {
        Ask::New { attachments, .. } => attachments
            .iter()
            .filter_map(|a| a.picture.as_ref())
            .fold(0u32, |sum, p| sum.saturating_add(p.tokens)),
        Ask::Again { .. } => 0,
    };
    let mut new_tokens = match &new_text {
        Some(t) => engine
            .count_tokens(t)
            .await?
            .saturating_add(new_picture_tokens),
        None => 0,
    };
    if tools_on {
        new_tokens = new_tokens.saturating_add(overhead);
    }
    let mut notices = Vec::new();
    match memory::check(&usage, new_tokens) {
        MemoryState::TooBig { needed, available } => {
            return Err(AppError::TooBig { needed, available });
        }
        MemoryState::NeedsCondense => {
            let condensed = match (conversation, base) {
                (Some(c), Some(leaf)) => {
                    memory::condense_detailed(store, engine, c, leaf, &system, new_tokens).await
                }
                _ => Err(AppError::CannotCondense(
                    crate::error::CondenseReason::NotEnough,
                )),
            };
            match condensed {
                Ok((cond, files_trimmed)) => {
                    notices.push((StreamKind::Condensed, cond.summary));
                    if files_trimmed {
                        notices.push((StreamKind::Warning, MSG_FILES_TRIMMED.to_string()));
                    }
                    // Re-measure once; never condense twice for one send.
                    let after = measure_branch(store, engine, conversation, base, &system).await?;
                    if new_tokens > free(&after) {
                        return Err(AppError::TooBig {
                            needed: new_tokens,
                            available: free(&after),
                        });
                    }
                    if memory::check(&after, new_tokens) == MemoryState::NeedsCondense {
                        notices.push((
                            StreamKind::Warning,
                            "Memory is almost full even after condensing. Start a new page soon."
                                .to_string(),
                        ));
                    }
                }
                // Never cut anything: warn and send it all; the engine
                // refuses with a plain message if it truly cannot fit.
                Err(e) => notices.push((StreamKind::Warning, condense_warning(&e))),
            }
        }
        MemoryState::Ok | MemoryState::Warn => {}
    }

    // Only now write anything.
    let (c, engine) = match conversation {
        Some(c) => (c, first.clone()),
        None => {
            // A new page uses the default model.
            let model = crate::library::default_installed_id(store, &crate::catalog::load());
            let c = conversations::create_conversation(store, DEFAULT_TITLE, model, project)?;
            guard = Some(streams.reserve(c)?);
            // Taken again now that the page holds its slot, so the engine
            // counts as in use by it.
            match engines.engine_for(Some(c)).await {
                Ok(e) => (c, e),
                Err(e) => {
                    let _ = conversations::delete_conversation(store, c);
                    return Err(e);
                }
            }
        }
    };
    let guard = guard.ok_or(AppError::Busy)?;
    let reply_slot = NewMessage {
        conversation_id: c,
        parent_id: base,
        role: Role::Assistant,
        content: String::new(),
        status: MessageStatus::Streaming,
        model_id: None,
        token_count: None,
    };
    let (user_id, assistant_id) = match &ask {
        Ask::New {
            parent,
            text,
            attachments,
            ..
        } => {
            // The message and its files are saved together or not at all.
            let (u, a) = conversations::insert_exchange_with(
                store,
                Some(NewMessage::user(c, *parent, text)),
                attachments,
                reply_slot,
            )?;
            let user_id = u.ok_or(AppError::NotFound)?;
            // The excerpts are saved with the message, before the reply
            // request is built, so a regenerate can reuse them.
            conversations::save_sources(store, user_id, &sources)?;
            (user_id, a)
        }
        Ask::Again { user, .. } => {
            let (_, a) = conversations::insert_exchange(store, None, reply_slot)?;
            (user.id, a)
        }
    };
    streams.attach(c, assistant_id);

    let finish = async {
        let path = tree::path_to(store, user_id)?;
        if web && let Some(plan) = tool_plan.as_mut() {
            plan.web = Some(allowed_urls(&path));
        }
        let conds = conversations::condensations_for(store, c)?;
        let files = attachments::files_for(store, &path)?;
        let messages = prompt::assemble(&path, &conds, &system, &files, Some((user_id, &sources)));
        let raw_prompt_tokens = match engine.count_chat_tokens(&messages).await {
            Ok(n) => n,
            Err(_) => usage
                .used
                .saturating_add(new_tokens)
                .saturating_sub(if tools_on { overhead } else { 0 }),
        };
        let prompt_tokens = raw_prompt_tokens.saturating_add(if tools_on { overhead } else { 0 });
        // R12: never longer than the reserve the memory check holds back, so
        // one reply can never fill the page past what condensing can recover.
        // A thought reply may use more, since its thinking is spent first.
        let max_tokens = if think {
            thought_reply_max_tokens(engine.context_size(), prompt_tokens)
        } else {
            reply_max_tokens(engine.context_size(), prompt_tokens)
        };
        // A preset may ask for shorter replies, never longer ones.
        let max_tokens = preset
            .max_tokens
            .map_or(max_tokens, |m| m.min(max_tokens).max(16));
        let title = conversations::get_conversation(store, c)?.title;
        let user_text = path.last().map(|m| m.content.clone()).unwrap_or_default();
        let title_text = if user_text.trim().is_empty() {
            "Picture".to_string()
        } else {
            user_text
        };
        Ok::<_, AppError>((
            ChatRequest {
                messages,
                max_tokens,
                temperature: preset.temperature.unwrap_or(REPLY_TEMPERATURE),
                top_p: preset.top_p.unwrap_or(REPLY_TOP_P),
                top_k: preset.top_k,
                min_p: preset.min_p,
                repeat_penalty: preset.repeat_penalty,
                thinking_budget: if think {
                    Some(thinking_budget(max_tokens))
                } else {
                    None
                },
                tools: tool_plan.as_ref().map(|p| p.definitions.clone()),
            },
            (title == DEFAULT_TITLE).then_some(title_text),
            raw_prompt_tokens,
            tool_plan,
        ))
    };
    match finish.await {
        Ok((request, title_source, prompt_tokens, tools)) => Ok(PreparedReply {
            result: SendResult {
                conversation_id: c,
                user_message_id: user_id,
                assistant_message_id: assistant_id,
            },
            engine,
            request,
            notices,
            guard,
            title_source,
            prompt_tokens,
            tools,
            canvas: canvas_on,
            door: None,
        }),
        Err(e) => {
            // Never leave a reply slot "streaming" with nothing writing it.
            let _ = conversations::update_message_content(
                store,
                assistant_id,
                "",
                MessageStatus::Error,
            );
            Err(e)
        }
    }
}

/// Send `text` as a reply to `parent_id`, or as the first message of a new
/// conversation (`conversation_id` = `None`, `parent_id` = `None`).
///
/// `attachments` are saved with the message and sent to the model with it
/// (and with every later turn on this branch). They count toward the memory
/// check like the typed text does.
#[allow(clippy::too_many_arguments)]
pub async fn send_message(
    store: &Store,
    engines: &dyn EngineSource,
    streams: &Arc<ActiveStreams>,
    conversation_id: Option<ConversationId>,
    parent_id: Option<MessageId>,
    text: &str,
    attachments: &[NewAttachment],
    think: bool,
    web: bool,
    project: Option<ProjectId>,
    sources: Vec<Source>,
) -> Result<PreparedReply> {
    if text.trim().is_empty() && !attachments.iter().any(|a| a.picture.is_some()) {
        return Err(AppError::Invalid(MSG_EMPTY.into()));
    }
    match conversation_id {
        Some(c) => {
            conversations::get_conversation(store, c)?;
            // A second first message would silently fork the page.
            if parent_id.is_none() && !conversations::root_messages(store, c)?.is_empty() {
                return Err(AppError::Invalid(MSG_STALE_PAGE.into()));
            }
            if let Some(p) = parent_id
                && conversations::get_message(store, p)?.conversation_id != c
            {
                return Err(AppError::Invalid(
                    "That message is on a different page. Open its page and try again.".into(),
                ));
            }
        }
        None if parent_id.is_some() => {
            return Err(AppError::Invalid(
                "A reply needs the page it belongs to. Open the page and try again.".into(),
            ));
        }
        None => {
            if let Some(p) = project {
                projects::get(store, p)?;
            }
        }
    }
    prepare(
        store,
        engines,
        streams,
        Ask::New {
            conversation: conversation_id,
            parent: parent_id,
            text: text.to_string(),
            attachments: attachments.to_vec(),
            think,
            web,
            sources,
            project,
        },
    )
    .await
}

/// A new reply next to `assistant_message_id`, answering the same user message.
pub async fn regenerate(
    store: &Store,
    engines: &dyn EngineSource,
    streams: &Arc<ActiveStreams>,
    assistant_message_id: MessageId,
) -> Result<PreparedReply> {
    let mut reply = conversations::get_message(store, assistant_message_id)?;
    // Asked about a switch note (the page's end right after a switch): write
    // again the last real reply above it.
    while reply.marker.is_some() {
        reply = match reply.parent_id {
            Some(p) => conversations::get_message(store, p)?,
            None => return Err(AppError::Invalid(MSG_NOTHING_TO_REGENERATE.into())),
        };
    }
    let user = match (reply.role, reply.parent_id) {
        (Role::Assistant, Some(p)) => conversations::get_message(store, p)?,
        _ => {
            return Err(AppError::Invalid(
                "Only a reply can be written again.".into(),
            ));
        }
    };
    if user.role != Role::User {
        return Err(AppError::Invalid(
            "Only a reply to your message can be written again.".into(),
        ));
    }
    let web = reply
        .tool_uses
        .iter()
        .any(|u| u.name == "web_search" || u.name == "read_web_page");
    prepare(
        store,
        engines,
        streams,
        Ask::Again {
            user,
            think: reply.reasoning.is_some(),
            web,
        },
    )
    .await
}

/// `text` as a new version of `user_message_id` (a sibling), then a reply to it.
///
/// `attachments`: `None` keeps the files the original message had (they are
/// copied to the new version); `Some(files)` uses exactly those instead.
pub async fn edit_message(
    store: &Store,
    engines: &dyn EngineSource,
    streams: &Arc<ActiveStreams>,
    user_message_id: MessageId,
    text: &str,
    attachments: Option<&[NewAttachment]>,
    sources: Vec<Source>,
) -> Result<PreparedReply> {
    let original = conversations::get_message(store, user_message_id)?;
    if original.role != Role::User {
        return Err(AppError::Invalid(
            "Only your own messages can be edited.".into(),
        ));
    }
    let files: Vec<NewAttachment> = match attachments {
        Some(f) => f.to_vec(),
        None => conversations::attachments_for(store, original.id)?
            .into_iter()
            .map(|a| NewAttachment {
                filename: a.filename,
                extracted_text: a.extracted_text,
                byte_size: a.byte_size,
                picture: a.picture,
            })
            .collect(),
    };
    if text.trim().is_empty() && !files.iter().any(|a| a.picture.is_some()) {
        return Err(AppError::Invalid(MSG_EMPTY.into()));
    }
    // Editing the first message makes a new first message on purpose, so it
    // skips `send_message`'s one-root check.
    prepare(
        store,
        engines,
        streams,
        Ask::New {
            conversation: Some(original.conversation_id),
            parent: original.parent_id,
            text: text.to_string(),
            attachments: files,
            think: false,
            web: false,
            sources,
            project: None,
        },
    )
    .await
}

/// How long the thinking took, when there was any: from the first thought to
/// the first answer token (or now, while thinking is still going).
fn thought_elapsed(first_thought: Option<Instant>, first_token: Option<Instant>) -> Option<i64> {
    first_thought.map(|start| (first_token.unwrap_or_else(Instant::now) - start).as_millis() as i64)
}

/// Save the reply's text and status, and its thinking when there is any.
fn save_reply(
    store: &Store,
    id: MessageId,
    content: &str,
    reasoning: &str,
    thought_ms: Option<i64>,
    status: MessageStatus,
) -> Result<()> {
    conversations::update_message_content(store, id, content, status)?;
    if !reasoning.is_empty() {
        conversations::update_message_reasoning(store, id, reasoning, thought_ms)?;
    }
    Ok(())
}

struct ReplyAccum<'a> {
    store: &'a Store,
    id: MessageId,
    emit: &'a (dyn Fn(ChatStream) + Send + Sync),
    content: String,
    reasoning: String,
    first_thought: Option<Instant>,
    first_token: Option<Instant>,
    last_save: Instant,
}

struct RoundResult {
    done: Option<bool>,
    failure: Option<String>,
    calls: Vec<crate::engine::ToolCall>,
    stream_error: Option<String>,
}

impl<'a> ReplyAccum<'a> {
    fn save_streaming(&mut self) {
        let _ = save_reply(
            self.store,
            self.id,
            &self.content,
            &self.reasoning,
            thought_elapsed(self.first_thought, self.first_token),
            MessageStatus::Streaming,
        );
        self.last_save = Instant::now();
    }

    fn maybe_save(&mut self) {
        if self.last_save.elapsed() >= FLUSH_EVERY {
            self.save_streaming();
        }
    }

    async fn stream_round(
        &mut self,
        engine: &dyn Engine,
        request: ChatRequest,
        cancel: CancellationToken,
        after_first: bool,
    ) -> RoundResult {
        let id = self.id;
        let (tx, mut rx) = mpsc::channel(64);
        let run = engine.stream(request, tx, cancel.clone());
        let consume = async {
            let mut first_in_round = true;
            let mut result = RoundResult {
                done: None,
                failure: None,
                calls: Vec::new(),
                stream_error: None,
            };
            while let Some(ev) = rx.recv().await {
                match ev {
                    StreamEvent::Thinking(t) => {
                        if self.first_thought.is_none() {
                            self.first_thought = Some(Instant::now());
                        }
                        self.reasoning.push_str(&t);
                        (self.emit)(ChatStream::new(id, StreamKind::Thinking, Some(t)));
                        self.maybe_save();
                    }
                    StreamEvent::Token(t) => {
                        if first_in_round {
                            first_in_round = false;
                            if after_first
                                && !self.content.is_empty()
                                && !self.content.ends_with('\n')
                            {
                                self.content.push_str("\n\n");
                                (self.emit)(ChatStream::new(
                                    id,
                                    StreamKind::Token,
                                    Some("\n\n".into()),
                                ));
                            }
                        }
                        if self.first_token.is_none() {
                            self.first_token = Some(Instant::now());
                        }
                        self.content.push_str(&t);
                        (self.emit)(ChatStream::new(id, StreamKind::Token, Some(t)));
                        self.maybe_save();
                    }
                    StreamEvent::Done { length_limited, .. } => result.done = Some(length_limited),
                    StreamEvent::Error(m) => result.failure = Some(m),
                    StreamEvent::ToolCalls(calls) => result.calls = calls,
                }
            }
            result
        };
        let (res, mut result) = tokio::join!(run, consume);
        result.stream_error = res.err().map(|e| e.to_string());
        result
    }
}

fn clip_output(s: &str) -> String {
    if s.chars().count() <= MAX_CONNECTION_OUTPUT_CHARS {
        s.to_string()
    } else {
        s.chars().take(MAX_CONNECTION_OUTPUT_CHARS).collect()
    }
}

fn pretty_arguments(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| raw.to_string()),
        Err(_) => raw.to_string(),
    }
}

fn call_arguments(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return serde_json::json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| serde_json::json!({}))
}

/// Asks the person (unless this tool is always allowed), then runs one
/// connection tool. Returns `None` when the reply was stopped while waiting.
/// `call_tool` performs the actual MCP call, so tests can substitute it.
#[allow(clippy::too_many_arguments)]
async fn run_connection_tool<F, Fut>(
    store: &Store,
    conns: &Arc<mcp::Manager>,
    reply_id: MessageId,
    call: &ToolCall,
    conn: &mcp::tools::ConnTool,
    cancel: &CancellationToken,
    emit: &(dyn Fn(ChatStream) + Send + Sync),
    call_tool: F,
) -> Option<ToolUse>
where
    F: FnOnce(i64, String, Value) -> Fut,
    Fut: std::future::Future<Output = (String, bool)>,
{
    if cancel.is_cancelled() {
        return None;
    }
    let always_allowed = mcp::store::get(store, conn.server_id)
        .map(|row| row.always_allow.iter().any(|t| t == &conn.tool))
        .unwrap_or(false);
    if !always_allowed {
        let ask = serde_json::json!({
            "callId": call.id,
            "server": conn.server,
            "tool": conn.tool,
            "arguments": pretty_arguments(&call.arguments),
        });
        let rx = conns.ask(reply_id.0, &call.id);
        emit(ChatStream::new(
            reply_id,
            StreamKind::ToolAsk,
            Some(ask.to_string()),
        ));
        let decision = tokio::select! {
            _ = cancel.cancelled() => return None,
            d = rx => d.unwrap_or(mcp::asks::Decision::Deny),
        };
        match decision {
            mcp::asks::Decision::Always => {
                let _ = mcp::store::set_always_allow(store, conn.server_id, &conn.tool, true);
            }
            mcp::asks::Decision::Once => {}
            mcp::asks::Decision::Deny => {
                return Some(ToolUse {
                    name: call.name.clone(),
                    label: format!("Didn't allow {} ({})", conn.tool, conn.server),
                    output:
                        "The user chose not to run this tool. Don't retry it; answer without it."
                            .to_string(),
                    ok: false,
                });
            }
        }
    }
    let args = call_arguments(&call.arguments);
    // Stopping does not wait for the program, but the call stays listed: it
    // may have done something already.
    let (text, ok) = tokio::select! {
        biased;
        _ = cancel.cancelled() => (MSG_TOOL_STOPPED.to_string(), false),
        r = call_tool(conn.server_id, conn.tool.clone(), args) => r,
    };
    Some(ToolUse {
        name: call.name.clone(),
        label: format!("Used {} ({})", conn.tool, conn.server),
        output: clip_output(&text),
        ok,
    })
}

/// Write the reply: emit notices, stream tokens, save every `FLUSH_EVERY`,
/// set the final status (with a last save, so no tail is lost), then free the
/// conversation and, after its first finished reply, give it a title.
pub async fn run_reply(
    store: &Store,
    prepared: PreparedReply,
    emit: &(dyn Fn(ChatStream) + Send + Sync),
) -> ReplyOutcome {
    let PreparedReply {
        result,
        engine,
        request,
        notices,
        guard,
        title_source,
        prompt_tokens,
        tools: mut tool_plan,
        canvas,
        door,
    } = prepared;
    let mut request = request;
    let web_ctx = match (tool_plan.as_mut().and_then(|plan| plan.web.take()), door) {
        (Some(allowed), Some(door)) => Some(tools::web::WebContext {
            door,
            allowed: Mutex::new(allowed),
        }),
        _ => None,
    };
    let id = result.assistant_message_id;
    for (kind, text) in notices {
        emit(ChatStream::new(id, kind, Some(text)));
    }
    let cancel = guard.cancel.clone();
    let mut acc = ReplyAccum {
        store,
        id,
        emit,
        content: String::new(),
        reasoning: String::new(),
        first_thought: None,
        first_token: None,
        last_save: Instant::now(),
    };
    let mut tool_uses: Vec<ToolUse> = Vec::new();
    let mut prompt = prompt_tokens;
    let mut rounds_with_tools = 0usize;
    let mut round_index = 0usize;
    let (done, failure, stream_error) = 'rounds: loop {
        round_index += 1;
        if round_index > 1 && cancel.is_cancelled() {
            break 'rounds (None, None, None);
        }
        let round_start = acc.content.len();
        let round = acc
            .stream_round(&*engine, request.clone(), cancel.clone(), round_index > 1)
            .await;
        let done = round.done;
        let failure = round.failure;
        let stream_error = round.stream_error;
        if done.is_none() || round.calls.is_empty() || request.tools.is_none() {
            break 'rounds (done, failure, stream_error);
        }
        let Some(plan) = tool_plan.as_ref() else {
            break 'rounds (done, failure, stream_error);
        };
        let mut round_results = Vec::new();
        let mut web_calls = 0usize;
        for call in &round.calls {
            if cancel.is_cancelled() {
                break 'rounds (None, None, stream_error);
            }
            let is_web = matches!(call.name.as_str(), "web_search" | "read_web_page");
            if is_web {
                web_calls += 1;
            }
            let used = if is_web && web_calls > MAX_WEB_CALLS_PER_ROUND {
                ToolUse {
                    name: call.name.clone(),
                    label: format!("Tried to use {}", call.name),
                    output: MSG_TOO_MANY_WEB.into(),
                    ok: false,
                }
            } else if let Some((conns, names)) = &plan.connections
                && let Some(conn) = names.get(&call.name)
            {
                let conns = Arc::clone(conns);
                let Some(used) = run_connection_tool(
                    store,
                    &conns,
                    id,
                    call,
                    conn,
                    &cancel,
                    emit,
                    |server_id, tool, args| {
                        let conns = Arc::clone(&conns);
                        async move { conns.call(server_id, &tool, args).await }
                    },
                )
                .await
                else {
                    break 'rounds (None, None, stream_error);
                };
                used
            } else {
                let context = ToolContext {
                    store,
                    folder_project: plan.folder_project,
                    context_size: engine.context_size(),
                    web: web_ctx.as_ref(),
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break 'rounds (None, None, stream_error),
                    used = tools::run(&context, call) => used,
                }
            };
            tool_uses.push(used.clone());
            let _ = conversations::update_message_tool_uses(store, id, &tool_uses);
            emit(ChatStream::new(
                id,
                StreamKind::Tool,
                Some(serde_json::to_string(&used).unwrap_or_default()),
            ));
            round_results.push((call.clone(), used));
        }
        let this_round_content = acc.content[round_start..].to_string();
        request.messages.push(ChatMessage::assistant_calls(
            this_round_content,
            round.calls,
        ));
        // The next round goes without tools. Small models still write a call
        // as text then, so the last result says plainly to answer now.
        let last_round = rounds_with_tools + 1 >= MAX_TOOL_ROUNDS;
        let count = round_results.len();
        let mut outputs = Vec::with_capacity(count);
        for (i, (call, used)) in round_results.into_iter().enumerate() {
            let mut output = used.output;
            if last_round && i + 1 == count {
                output.push_str(NO_MORE_TOOLS);
            }
            outputs.push(output.clone());
            request
                .messages
                .push(ChatMessage::tool_result(call.id, output));
        }
        request.thinking_budget = None;
        // Counting sends the page to a remote engine, so it neither starts
        // nor keeps the person waiting once they have pressed stop.
        let count = async {
            match engine.count_chat_tokens(&request.messages).await {
                Ok(n) => Some(n),
                Err(_) => {
                    let mut sum = prompt;
                    let mut ok = true;
                    for output in &outputs {
                        match engine.count_tokens(output).await {
                            Ok(n) => sum = sum.saturating_add(n),
                            Err(_) => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    ok.then_some(sum)
                }
            }
        };
        let raw_prompt = tokio::select! {
            biased;
            _ = cancel.cancelled() => break 'rounds (None, None, stream_error),
            n = count => n,
        };
        let Some(raw_prompt) = raw_prompt else {
            break 'rounds (None, Some(MSG_TOOLS_FULL.to_string()), stream_error);
        };
        prompt = raw_prompt;
        let with_overhead = raw_prompt.saturating_add(plan.overhead);
        if engine.context_size().saturating_sub(with_overhead) < MIN_ROUND_ROOM {
            break 'rounds (None, Some(MSG_TOOLS_FULL.to_string()), stream_error);
        }
        let mut max_tokens = reply_max_tokens(engine.context_size(), with_overhead);
        if let Some(m) = plan.preset_max {
            max_tokens = max_tokens.min(m).max(16);
        }
        request.max_tokens = max_tokens;
        rounds_with_tools += 1;
        if rounds_with_tools >= MAX_TOOL_ROUNDS {
            request.tools = None;
        }
    };

    if let Some(plan) = &tool_plan
        && let Some((conns, _)) = &plan.connections
    {
        conns.drop_asks(id.0);
    }
    let content = acc.content;
    let reasoning = acc.reasoning;
    let first_thought = acc.first_thought;
    let first_token = acc.first_token;
    let (status, last) = if let Some(length_limited) = done {
        (
            MessageStatus::Complete,
            ChatStream {
                length_limited,
                ..ChatStream::new(id, StreamKind::Done, None)
            },
        )
    } else if cancel.is_cancelled() {
        (
            MessageStatus::Stopped,
            ChatStream::new(id, StreamKind::Stopped, None),
        )
    } else {
        let msg = failure
            .or(stream_error)
            .unwrap_or_else(|| MSG_INTERRUPTED.to_string());
        // Partial text is kept and marked interrupted; with nothing written
        // the reply is an error and is never sent back to the model.
        let status = if content.trim().is_empty() {
            MessageStatus::Error
        } else {
            MessageStatus::Interrupted
        };
        (status, ChatStream::new(id, StreamKind::Error, Some(msg)))
    };
    let mut applied = false;
    if canvas
        && status == MessageStatus::Complete
        && let Ok(Some(cv)) = canvas_store::get(store, result.conversation_id)
        && let Some(doc) = canvas::reply_document(&content, &cv.content)
        && canvas_store::apply_reply(store, result.conversation_id, id, &doc).is_ok()
    {
        applied = true;
    }
    let saved = save_reply(
        store,
        id,
        &content,
        &reasoning,
        thought_elapsed(first_thought, first_token),
        status,
    );
    emit(last);
    if saved.is_err() {
        emit(ChatStream::new(
            id,
            StreamKind::Error,
            Some("This reply could not be saved. Copy it now if you need it.".into()),
        ));
    }
    if applied {
        emit(ChatStream::new(id, StreamKind::Canvas, None));
    }
    let streams = guard.streams.clone();
    // Free the page before titling, so the next message is not held up.
    drop(guard);

    if status == MessageStatus::Complete
        && !streams.is_deleting()
        && let Some(user_text) = title_source
    {
        let c = result.conversation_id;
        let still_untitled = conversations::get_conversation(store, c)
            .map(|s| s.title == DEFAULT_TITLE)
            .unwrap_or(false);
        if still_untitled {
            let title = titles::generate(&*engine, &user_text, &content).await;
            // The user may have renamed it meanwhile; theirs wins.
            let still_untitled = conversations::get_conversation(store, c)
                .map(|s| s.title == DEFAULT_TITLE)
                .unwrap_or(false);
            // Not while all data is being deleted: ids start over afterwards.
            if still_untitled
                && !streams.is_deleting()
                && title != DEFAULT_TITLE
                && conversations::rename_conversation(store, c, &title).is_ok()
            {
                emit(ChatStream::new(id, StreamKind::Title, Some(title)));
            }
        }
    }
    // After the reply and the title: offer a lasting fact about the person.
    if status == MessageStatus::Complete && !streams.is_deleting() {
        let parent = conversations::get_message(store, id)
            .ok()
            .and_then(|reply| reply.parent_id)
            .and_then(|pid| conversations::get_message(store, pid).ok());
        if let Some(parent) = parent
            && parent.role == Role::User
            && let Some(fact) = about_suggest::suggest(store, &*engine, &parent.content).await
            && !streams.is_deleting()
        {
            emit(ChatStream::new(id, StreamKind::About, Some(fact)));
        }
    }
    ReplyOutcome { status, content }
}

/// Stops the reply if it is being written; does nothing otherwise.
pub fn stop_generation(streams: &ActiveStreams, id: MessageId) {
    streams.stop(id);
}

/// The branch ending at `leaf_id` (followed down to its newest leaf), or the
/// conversation's active branch. Reads only; `switch_branch` changes the
/// active branch.
pub async fn get_thread(
    store: &Store,
    engine: Option<&dyn Engine>,
    conversation_id: ConversationId,
    leaf_id: Option<MessageId>,
) -> Result<Thread> {
    let conv = conversations::get_conversation(store, conversation_id)?;
    let start = match leaf_id {
        Some(l) => {
            if conversations::get_message(store, l)?.conversation_id != conversation_id {
                return Err(AppError::Invalid(
                    "That message is on a different page.".into(),
                ));
            }
            Some(l)
        }
        None => match conv.active_leaf_id {
            Some(l) => Some(l),
            None => conversations::root_messages(store, conversation_id)?
                .last()
                .map(|m| m.id),
        },
    };
    let leaf = match start {
        Some(s) => Some(tree::latest_leaf_under(store, s)?),
        None => None,
    };
    let path = existing_path(store, leaf)?;
    let files: Files = attachments::files_for(store, &path)?;
    let conds = conversations::condensations_for(store, conversation_id)?;
    let condensations: Vec<CondensationMark> = conds
        .iter()
        .filter(|c| path.iter().any(|m| m.id == c.last_message_id))
        .map(|c| CondensationMark {
            after_message_id: c.last_message_id,
            summary: c.summary.clone(),
        })
        .collect();
    let preset = presets::for_page(store, Some(conversation_id))?;
    let memory = match engine {
        Some(e) => memory::measure(
            e,
            &prompt::assemble(
                &path,
                &conds,
                &system_for(store, &preset, page_project(store, Some(conversation_id))),
                &files,
                None,
            ),
        )
        .await
        .ok()
        .map(|u| MemoryView {
            used: u.used,
            capacity: u.usable(),
            state: memory::check(&u, 0),
        }),
        None => None,
    };
    let mut messages = Vec::with_capacity(path.len());
    for m in path {
        let siblings = tree::siblings(store, m.id)?;
        let attachments = files
            .get(&m.id)
            .map(|f| f.iter().map(AttachmentRef::from).collect())
            .unwrap_or_default();
        let marker = m.switch_marker();
        if m.marker.is_some() && marker.is_none() {
            // A marker this version cannot read: leave it out rather than
            // show its fixed text as if someone had said it.
            continue;
        }
        let sources = if m.role == Role::User {
            conversations::sources_of(store, m.id)?
                .iter()
                .map(SourceRef::from)
                .collect()
        } else {
            Vec::new()
        };
        let canvas = if m.role == Role::Assistant {
            canvas_store::is_canvas_reply(store, m.id)?
        } else {
            false
        };
        messages.push(ThreadMessage {
            message: m,
            siblings,
            attachments,
            sources,
            canvas,
            marker,
        });
    }
    // Never leave a summary anchored on a row that is not shown.
    let condensations: Vec<CondensationMark> = condensations
        .into_iter()
        .filter(|c| messages.iter().any(|t| t.message.id == c.after_message_id))
        .collect();
    Ok(Thread {
        conversation_id,
        title: conv.title,
        leaf_id: leaf,
        messages,
        condensations,
        memory,
    })
}

/// Makes the newest branch through `message_id` the active one and returns it.
pub async fn switch_branch(
    store: &Store,
    engine: Option<&dyn Engine>,
    message_id: MessageId,
) -> Result<Thread> {
    let m = conversations::get_message(store, message_id)?;
    let leaf = tree::latest_leaf_under(store, m.id)?;
    conversations::set_active_leaf(store, m.conversation_id, leaf)?;
    get_thread(store, engine, m.conversation_id, Some(leaf)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::FakeEngine;
    use crate::store::testutil::fresh;

    #[test]
    fn a_thought_reply_may_use_half_the_context() {
        assert_eq!(thought_reply_max_tokens(2048, 100), 1024);
        assert_eq!(thought_reply_max_tokens(2048, 1500), 548);
        assert_eq!(
            thought_reply_max_tokens(2048, 2040),
            reply_max_tokens(2048, 2040)
        );
        assert_eq!(thinking_budget(1024), 614);
        assert_eq!(thinking_budget(16), 9);
    }

    #[test]
    fn excerpt_budget_grows_with_the_context_then_stops() {
        assert_eq!(excerpt_budget_chars(4096), 3584);
        assert_eq!(excerpt_budget_chars(32768), 5250);
        assert_eq!(excerpt_budget_chars(512), 448);
    }

    #[tokio::test]
    async fn sources_are_sent_saved_and_reused_on_regenerate() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let sources = vec![
            Source {
                rel_path: "notes/a.md".into(),
                start_line: 1,
                text: "the first excerpt".into(),
            },
            Source {
                rel_path: "notes/b.md".into(),
                start_line: 5,
                text: "the second excerpt".into(),
            },
        ];
        engine.push_reply("answer").push_reply("A title");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "what?",
            &[],
            false,
            false,
            None,
            sources.clone(),
        )
        .await
        .unwrap();
        let res = prepared.result;
        run_reply(&store, prepared, &|_| {}).await;

        // The reply request carries both excerpts before the question.
        let last = engine.requests()[0].messages.last().unwrap().clone();
        assert!(last.content.starts_with(prompt::EXCERPTS_LEAD));
        assert!(last.content.contains("the first excerpt"));
        assert!(last.content.contains("the second excerpt"));

        // They are saved with the message.
        let saved = conversations::sources_of(&store, res.user_message_id).unwrap();
        assert_eq!(saved, sources);

        // Writing the reply again reuses the same excerpts.
        engine.push_reply("another answer");
        let p = regenerate(&store, &engine, &streams, res.assistant_message_id)
            .await
            .unwrap();
        run_reply(&store, p, &|_| {}).await;
        let last = engine
            .requests()
            .last()
            .unwrap()
            .messages
            .last()
            .unwrap()
            .clone();
        assert!(last.content.starts_with(prompt::EXCERPTS_LEAD));
        assert!(last.content.contains("the first excerpt"));
        assert!(last.content.contains("the second excerpt"));

        // The thread reports them for the interface.
        let thread = get_thread(&store, Some(&engine), res.conversation_id, None)
            .await
            .unwrap();
        let user = thread
            .messages
            .iter()
            .find(|m| m.message.id == res.user_message_id)
            .unwrap();
        assert_eq!(user.sources.len(), 2);
        assert_eq!(user.sources[0].rel_path, "notes/a.md");
        assert_eq!(user.sources[1].start_line, 5);
    }

    #[tokio::test]
    async fn about_fact_is_emitted_after_done() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };

        // A first exchange titles the page, so the second send only asks for a fact.
        engine.push_reply("ok").push_reply("Greeting");
        let first_prepared = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let first = first_prepared.result;
        run_reply(&store, first_prepared, &emit).await;

        engine
            .push_reply("Cook a salad.")
            .push_reply("I'm vegetarian.");
        let second_prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(first.conversation_id),
            Some(first.assistant_message_id),
            "I'm vegetarian, what should I cook?",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let reply_id = second_prepared.result.assistant_message_id;
        run_reply(&store, second_prepared, &emit).await;

        let events = events.lock().unwrap().clone();
        let done = events
            .iter()
            .position(|e| e.assistant_message_id == reply_id && e.kind == StreamKind::Done)
            .unwrap();
        let about = events
            .iter()
            .position(|e| e.assistant_message_id == reply_id && e.kind == StreamKind::About)
            .unwrap();
        assert!(about > done, "about comes after done");
        assert_eq!(events[about].text.as_deref(), Some("I'm vegetarian."));
    }

    #[tokio::test]
    async fn a_new_page_in_a_project_gets_its_instructions() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let p = projects::create(&store, "Thesis").unwrap();
        projects::set_instructions(&store, p.id, "Use British spelling.").unwrap();
        about::add(&store, "I live in Leeds.").unwrap();

        engine.push_reply("ok").push_reply("Title");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "hi",
            &[],
            false,
            false,
            Some(p.id),
            Vec::new(),
        )
        .await
        .unwrap();
        let c = prepared.result.conversation_id;
        run_reply(&store, prepared, &|_| {}).await;

        assert_eq!(
            conversations::get_conversation(&store, c)
                .unwrap()
                .project_id,
            Some(p.id)
        );
        let system = &engine.requests()[0].messages[0].content;
        let instructions = system
            .find("\n\nInstructions for this project:\nUse British spelling.")
            .expect("project block");
        let about_at = system.find("I live in Leeds.").expect("about block");
        assert!(instructions > 0 && instructions < about_at, "{system}");
    }

    fn titled_page(store: &Store) -> ConversationId {
        conversations::create_conversation(store, "Chat", None, None).unwrap()
    }

    fn calc_call_script() -> Vec<StreamEvent> {
        vec![
            StreamEvent::ToolCalls(vec![crate::engine::ToolCall {
                id: "c1".into(),
                name: "calculate".into(),
                arguments: r#"{"expression":"6*7"}"#.into(),
            }]),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]
    }

    #[tokio::test]
    async fn a_tool_call_runs_and_the_model_continues_with_its_result() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };
        engine
            .push_script(calc_call_script())
            .push_reply("It is 42.");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "6*7?",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let reply_id = prepared.result.assistant_message_id;
        let outcome = run_reply(&store, prepared, &emit).await;
        assert_eq!(outcome.content, "It is 42.");
        assert_eq!(outcome.status, MessageStatus::Complete);
        let saved = conversations::get_message(&store, reply_id).unwrap();
        assert_eq!(saved.content, "It is 42.");
        assert_eq!(saved.tool_uses.len(), 1);
        assert!(saved.tool_uses[0].ok);
        assert_eq!(saved.tool_uses[0].output, "42");
        let requests = engine.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].tools.is_some());
        let msgs = &requests[1].messages;
        assert_eq!(
            msgs[msgs.len() - 2],
            ChatMessage::assistant_calls("", calc_call_script_call())
        );
        assert_eq!(msgs[msgs.len() - 1], ChatMessage::tool_result("c1", "42"));
        let event_count = events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.kind == StreamKind::Tool)
            .count();
        assert_eq!(event_count, 1);
    }

    fn calc_call_script_call() -> Vec<crate::engine::ToolCall> {
        vec![crate::engine::ToolCall {
            id: "c1".into(),
            name: "calculate".into(),
            arguments: r#"{"expression":"6*7"}"#.into(),
        }]
    }

    #[tokio::test]
    async fn tools_are_off_when_the_setting_is_off_or_the_model_cannot_use_them() {
        let (_d, _k, store) = fresh();
        let streams = Arc::new(ActiveStreams::default());
        let engine = FakeEngine::new(4096).with_tools(true);
        crate::store::settings::set(&store, settings::TOOLS_ENABLED, &false).unwrap();
        let c = titled_page(&store);
        engine.push_reply("ok");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        assert!(engine.requests()[0].tools.is_none());

        let (_d2, _k2, store2) = fresh();
        let engine2 = FakeEngine::new(4096);
        let c2 = titled_page(&store2);
        engine2.push_reply("ok");
        let prepared = send_message(
            &store2,
            &engine2,
            &streams,
            Some(c2),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store2, prepared, &|_| {}).await;
        assert!(engine2.requests()[0].tools.is_none());
    }

    #[tokio::test]
    async fn five_rounds_max_before_the_model_must_answer() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        for _ in 0..4 {
            engine.push_script(calc_call_script());
        }
        engine.push_reply("Done.");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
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
        run_reply(&store, prepared, &|_| {}).await;
        let requests = engine.requests();
        assert_eq!(requests.len(), 5);
        assert!(requests[3].tools.is_some());
        assert!(requests[4].tools.is_none());
    }

    #[tokio::test]
    async fn rounds_are_joined_with_a_blank_line() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_script(vec![
            StreamEvent::Token("Let me check.".into()),
            StreamEvent::ToolCalls(calc_call_script_call()),
            StreamEvent::Done {
                completion_tokens: 3,
                length_limited: false,
            },
        ]);
        engine.push_reply("Done.");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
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
        let outcome = run_reply(&store, prepared, &|_| {}).await;
        assert_eq!(
            outcome.content,
            "Let me check.

Done."
        );
        let second = &engine.requests()[1];
        assert_eq!(
            second.messages[second.messages.len() - 2],
            ChatMessage::assistant_calls("Let me check.", calc_call_script_call())
        );
    }

    #[tokio::test]
    async fn the_round_without_tools_is_told_to_answer() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        for _ in 0..MAX_TOOL_ROUNDS {
            engine.push_script(calc_call_script());
        }
        engine.push_reply("42");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "6*7?",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        let requests = engine.requests();
        assert_eq!(requests.len(), MAX_TOOL_ROUNDS + 1);
        let last = requests.last().unwrap();
        assert!(last.tools.is_none());
        let results: Vec<_> = last
            .messages
            .iter()
            .filter(|m| m.tool_call_id.is_some())
            .collect();
        assert_eq!(results.len(), MAX_TOOL_ROUNDS);
        assert!(results.last().unwrap().content.ends_with(NO_MORE_TOOLS));
        for earlier in &results[..results.len() - 1] {
            assert!(!earlier.content.contains(NO_MORE_TOOLS));
        }
        // Rounds that still have tools are not told to stop.
        assert!(
            requests[MAX_TOOL_ROUNDS - 1]
                .messages
                .iter()
                .all(|m| !m.content.contains(NO_MORE_TOOLS))
        );
    }

    #[tokio::test]
    async fn thinking_is_off_on_later_rounds() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_script(calc_call_script()).push_reply("42");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "6*7?",
            &[],
            true,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        let requests = engine.requests();
        assert!(requests[0].thinking_budget.is_some());
        assert_eq!(requests[1].thinking_budget, None);
    }

    #[tokio::test]
    async fn a_page_in_a_project_without_a_folder_gets_two_tools() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let p = projects::create(&store, "No folder").unwrap();
        engine.push_reply("ok").push_reply("Title");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "hi",
            &[],
            false,
            false,
            Some(p.id),
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        let tools = engine.requests()[0].tools.clone().unwrap();
        assert_eq!(tools.as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_missing_project_is_refused_before_anything_is_saved() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let err = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "hi",
            &[],
            false,
            false,
            Some(ProjectId(999)),
            Vec::new(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(err, AppError::Invalid(ref m) if m == projects::MSG_MISSING));
        assert!(
            conversations::list_conversations(&store, None)
                .unwrap()
                .is_empty()
        );
    }

    fn picture_file(name: &str, tokens: u32) -> NewAttachment {
        NewAttachment {
            filename: name.into(),
            extracted_text: String::new(),
            byte_size: 4,
            picture: Some(conversations::Picture {
                jpeg: vec![0xFF, 0xD8, 0xFF, 0xE0],
                tokens,
                width: 4,
                height: 3,
            }),
        }
    }

    #[tokio::test]
    async fn a_picture_with_no_text_sends_and_titles_the_page_picture() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_vision(true);
        let streams = Arc::new(ActiveStreams::default());
        engine
            .push_reply("It is a cat.")
            .push_script(vec![StreamEvent::Error("gone".into())]);
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "",
            &[picture_file("cat.png", 12)],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let res = prepared.result;
        run_reply(&store, prepared, &|_| {}).await;

        let u = conversations::get_message(&store, res.user_message_id).unwrap();
        assert_eq!(u.content, "");
        let atts = conversations::attachments_for(&store, res.user_message_id).unwrap();
        assert_eq!(atts.len(), 1);
        assert!(atts[0].picture.is_some());
        let req = &engine.requests()[0];
        let user = req.messages.iter().find(|m| m.role == Role::User).unwrap();
        assert_eq!(user.images.len(), 1);
        assert_eq!(user.images[0].name, "cat.png");
        assert_eq!(
            conversations::get_conversation(&store, res.conversation_id)
                .unwrap()
                .title,
            "Picture"
        );
    }

    #[tokio::test]
    async fn a_picture_is_refused_when_the_model_cannot_see_and_saves_nothing() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let err = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "look",
            &[picture_file("cat.png", 12)],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(err, AppError::Invalid(ref m) if m == MSG_CANT_SEE));
        for table in ["conversations", "messages", "attachments"] {
            let n: i64 = store
                .conn()
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
        assert!(engine.requests().is_empty());
    }

    fn connection_row(store: &Store) -> crate::mcp::store::ServerRow {
        crate::mcp::store::add(
            store,
            &crate::mcp::config::ServerSpec {
                name: "files".into(),
                command: "tool".into(),
                args: Vec::new(),
                env: std::collections::BTreeMap::new(),
            },
        )
        .unwrap()
    }

    fn fake_defs(server: &str, tool: &str, server_id: i64) -> mcp::tools::ConnDefs {
        let name = format!("{server}__{tool}");
        let def = serde_json::json!({
            "type": "function",
            "function": {
                "name": name,
                "description": format!("({server}) Does {tool}"),
                "parameters": {"type": "object", "properties": {}}
            }
        });
        let source = mcp::tools::ConnTool {
            server_id,
            server: server.into(),
            tool: tool.into(),
        };
        mcp::tools::ConnDefs::for_test(vec![def], HashMap::from([(name, source)]))
    }

    #[tokio::test]
    async fn add_connections_too_big_warns_and_leaves_tools_alone() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        let row = connection_row(&store);
        let mut prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let before = prepared.request.tools.clone();
        let before_max = prepared.request.max_tokens;

        // 6,000 characters is about 1,500 tokens, more than a third of 4096.
        let huge = serde_json::json!({
            "type": "function",
            "function": {
                "name": "files__read",
                "description": "x".repeat(6000),
                "parameters": {"type": "object", "properties": {}}
            }
        });
        let source = mcp::tools::ConnTool {
            server_id: row.id,
            server: "files".into(),
            tool: "read".into(),
        };
        let defs = mcp::tools::ConnDefs::for_test(
            vec![huge],
            HashMap::from([("files__read".to_string(), source)]),
        );
        let conns = Arc::new(mcp::Manager::default());
        prepared.add_connection_defs(defs, &conns);

        assert_eq!(prepared.request.tools, before);
        assert_eq!(prepared.request.max_tokens, before_max);
        assert!(prepared.tools.as_ref().unwrap().connections.is_none());
        assert_eq!(
            prepared.notices.last(),
            Some(&(StreamKind::Warning, MSG_CONNECTIONS_TOO_BIG.to_string()))
        );
    }

    #[tokio::test]
    async fn add_connections_appends_definitions_and_recomputes_reply_room() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        let row = connection_row(&store);
        let mut prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let before_overhead = prepared.tools.as_ref().unwrap().overhead;
        let before_len = prepared
            .request
            .tools
            .as_ref()
            .unwrap()
            .as_array()
            .unwrap()
            .len();
        let defs = fake_defs("files", "read", row.id);
        let extra = mcp::tools::tokens_estimate(defs.chars);
        let conns = Arc::new(mcp::Manager::default());
        prepared.add_connection_defs(defs, &conns);

        assert!(prepared.notices.is_empty());
        let plan = prepared.tools.as_ref().unwrap();
        assert_eq!(plan.overhead, before_overhead.saturating_add(extra));
        assert!(plan.connections.is_some());
        assert_eq!(
            prepared
                .request
                .tools
                .as_ref()
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            before_len + 1
        );
    }

    #[tokio::test]
    async fn a_denied_connection_call_is_not_run() {
        let (_d, _k, store) = fresh();
        let row = connection_row(&store);
        let conns = Arc::new(mcp::Manager::default());
        let call = ToolCall {
            id: "c1".into(),
            name: "files__read".into(),
            arguments: r#"{"path":"a.txt"}"#.into(),
        };
        let conn = mcp::tools::ConnTool {
            server_id: row.id,
            server: "files".into(),
            tool: "read".into(),
        };
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };
        let called = Arc::new(Mutex::new(false));
        let called2 = called.clone();
        let answer = {
            let conns = conns.clone();
            let events = events.clone();
            async move {
                loop {
                    if events
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|e| e.kind == StreamKind::ToolAsk)
                    {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                let ask = events
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|e| e.kind == StreamKind::ToolAsk)
                    .unwrap()
                    .text
                    .clone()
                    .unwrap();
                let v: Value = serde_json::from_str(&ask).unwrap();
                assert_eq!(v["callId"], "c1");
                assert_eq!(v["server"], "files");
                assert_eq!(v["tool"], "read");
                assert_eq!(v["arguments"], "{\n  \"path\": \"a.txt\"\n}");
                assert!(conns.answer(42, "c1", mcp::asks::Decision::Deny));
            }
        };
        let cancel = CancellationToken::new();
        let (used, ()) = tokio::join!(
            run_connection_tool(
                &store,
                &conns,
                MessageId(42),
                &call,
                &conn,
                &cancel,
                &emit,
                move |_, _, _| {
                    *called2.lock().unwrap() = true;
                    async { ("ran".to_string(), true) }
                },
            ),
            answer,
        );
        let used = used.unwrap();
        assert!(!*called.lock().unwrap());
        assert_eq!(used.name, "files__read");
        assert_eq!(used.label, "Didn't allow read (files)");
        assert_eq!(
            used.output,
            "The user chose not to run this tool. Don't retry it; answer without it."
        );
        assert!(!used.ok);
    }

    #[tokio::test]
    async fn stopping_does_not_wait_for_a_running_connection_tool() {
        let (_d, _k, store) = fresh();
        let row = connection_row(&store);
        mcp::store::set_always_allow(&store, row.id, "read", true).unwrap();
        let conns = Arc::new(mcp::Manager::default());
        let call = ToolCall {
            id: "c1".into(),
            name: "files__read".into(),
            arguments: "{}".into(),
        };
        let conn = mcp::tools::ConnTool {
            server_id: row.id,
            server: "files".into(),
            tool: "read".into(),
        };
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let used = tokio::time::timeout(
            Duration::from_secs(5),
            run_connection_tool(
                &store,
                &conns,
                MessageId(1),
                &call,
                &conn,
                &cancel,
                &|_| {},
                move |_, _, _| async move {
                    stop.cancel(); // the person presses stop while it runs
                    std::future::pending().await
                },
            ),
        )
        .await
        .expect("stop waited for the tool")
        .expect("a tool that started must stay listed under the reply");
        assert_eq!(used.label, "Used read (files)");
        assert_eq!(used.output, MSG_TOOL_STOPPED);
        assert!(!used.ok);
    }

    #[tokio::test]
    async fn stopping_during_the_last_tool_sends_nothing_more_to_the_engine() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_script(vec![
            StreamEvent::ToolCalls(vec![ToolCall {
                id: "c1".into(),
                name: "calculate".into(),
                arguments: r#"{"expression":"2+2"}"#.into(),
            }]),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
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
        let reply_id = prepared.result.assistant_message_id;
        let counted = engine.chat_counts();
        let stopper = streams.clone();
        run_reply(&store, prepared, &move |e| {
            if e.kind == StreamKind::Tool {
                stopper.stop_all();
            }
        })
        .await;
        let saved = conversations::get_message(&store, reply_id).unwrap();
        assert_eq!(saved.status, MessageStatus::Stopped);
        assert_eq!(saved.tool_uses.len(), 1);
        assert_eq!(engine.chat_counts(), counted);
        assert_eq!(engine.requests().len(), 1);
    }

    #[tokio::test]
    async fn stopping_does_not_wait_for_a_slow_web_search() {
        let (_d, store, door) = crate::net::tests::door();
        let server = httpmock::MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.path("/search");
                then.status(200)
                    .delay(Duration::from_secs(20))
                    .body("{\"results\":[]}");
            })
            .await;
        crate::store::settings::set(
            &store,
            crate::commands::settings::WEB_SEARCH_SEARXNG,
            &server.base_url(),
        )
        .unwrap();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_script(vec![
            StreamEvent::ToolCalls(vec![ToolCall {
                id: "c1".into(),
                name: "web_search".into(),
                arguments: r#"{"query":"tides"}"#.into(),
            }]),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let mut prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "go",
            &[],
            false,
            true,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        prepared.attach_door(Arc::new(door));
        let reply_id = prepared.result.assistant_message_id;
        let stop = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            streams.stop_all();
        };
        let run = async {
            tokio::join!(run_reply(&store, prepared, &|_| {}), stop);
        };
        tokio::time::timeout(Duration::from_secs(10), run)
            .await
            .expect("stop waited for the search");
        let saved = conversations::get_message(&store, reply_id).unwrap();
        assert_eq!(saved.status, MessageStatus::Stopped);
        // The search may have left this computer, so it is in the log.
        let log = crate::store::network_log::list(&store, 10).unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].status, 0);
    }

    #[tokio::test]
    async fn an_always_allowed_connection_tool_skips_the_ask() {
        let (_d, _k, store) = fresh();
        let row = connection_row(&store);
        mcp::store::set_always_allow(&store, row.id, "read", true).unwrap();
        let conns = Arc::new(mcp::Manager::default());
        let call = ToolCall {
            id: "c1".into(),
            name: "files__read".into(),
            arguments: r#"{"path":"a.txt"}"#.into(),
        };
        let conn = mcp::tools::ConnTool {
            server_id: row.id,
            server: "files".into(),
            tool: "read".into(),
        };
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };
        let used = run_connection_tool(
            &store,
            &conns,
            MessageId(1),
            &call,
            &conn,
            &CancellationToken::new(),
            &emit,
            |_, _, args| async move {
                assert_eq!(args, serde_json::json!({"path": "a.txt"}));
                ("hello".to_string(), true)
            },
        )
        .await
        .unwrap();
        assert!(events.lock().unwrap().is_empty());
        assert_eq!(used.name, "files__read");
        assert_eq!(used.label, "Used read (files)");
        assert_eq!(used.output, "hello");
        assert!(used.ok);
    }

    #[tokio::test]
    async fn stop_while_asking_ends_stopped() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        let row = connection_row(&store);
        let conns = Arc::new(mcp::Manager::default());
        engine.push_script(vec![
            StreamEvent::ToolCalls(vec![ToolCall {
                id: "c1".into(),
                name: "files__read".into(),
                arguments: "{}".into(),
            }]),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };
        let mut prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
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
        let reply_id = prepared.result.assistant_message_id;
        prepared.add_connection_defs(fake_defs("files", "read", row.id), &conns);

        let stopper = {
            let events = events.clone();
            let streams = streams.clone();
            async move {
                loop {
                    if events.lock().unwrap().iter().any(|e| {
                        e.assistant_message_id == reply_id && e.kind == StreamKind::ToolAsk
                    }) {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                stop_generation(&streams, reply_id);
            }
        };
        let (out, ()) = tokio::join!(run_reply(&store, prepared, &emit), stopper);
        assert_eq!(out.status, MessageStatus::Stopped);
        assert_eq!(
            conversations::get_message(&store, reply_id).unwrap().status,
            MessageStatus::Stopped
        );
        assert_eq!(
            events.lock().unwrap().last().unwrap().kind,
            StreamKind::Stopped
        );
        assert!(!conns.answer(reply_id.0, "c1", mcp::asks::Decision::Deny));
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .all(|e| e.kind != StreamKind::Tool)
        );
    }

    fn tool_names(value: &Value) -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap().to_string())
            .collect()
    }

    fn test_message(role: Role, content: &str, tool_uses: Vec<ToolUse>) -> Message {
        Message {
            id: MessageId(1),
            conversation_id: ConversationId(1),
            parent_id: None,
            role,
            content: content.into(),
            status: MessageStatus::Complete,
            model_id: None,
            token_count: None,
            created_at: 0,
            marker: None,
            reasoning: None,
            thought_ms: None,
            tool_uses,
        }
    }

    #[tokio::test]
    async fn web_reply_offers_web_tools_and_the_system_line() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_reply("ok");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            true,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        let req = &engine.requests()[0];
        let names = tool_names(req.tools.as_ref().unwrap());
        assert!(names.contains(&"web_search".to_string()));
        assert!(names.contains(&"read_web_page".to_string()));
        assert!(names.contains(&"calculate".to_string()));
        assert_eq!(req.messages[0].role, Role::System);
        assert!(req.messages[0].content.ends_with(WEB_SYSTEM_LINE));
    }

    #[tokio::test]
    async fn plain_reply_never_has_web_tools() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_reply("ok");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        let req = &engine.requests()[0];
        let names = tool_names(req.tools.as_ref().unwrap());
        assert!(!names.contains(&"web_search".to_string()));
        assert!(!names.contains(&"read_web_page".to_string()));
        assert!(
            req.messages
                .iter()
                .all(|m| !m.content.contains(WEB_SYSTEM_LINE))
        );
    }

    #[tokio::test]
    async fn web_reply_works_with_tools_setting_off() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        crate::store::settings::set(&store, settings::TOOLS_ENABLED, &false).unwrap();
        let c = titled_page(&store);
        engine.push_reply("ok");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            true,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        run_reply(&store, prepared, &|_| {}).await;
        let req = &engine.requests()[0];
        assert_eq!(
            tool_names(req.tools.as_ref().unwrap()),
            vec!["web_search".to_string(), "read_web_page".to_string()]
        );
    }

    #[tokio::test]
    async fn cannot_search_without_tool_support() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let err = send_message(
            &store,
            &engine,
            &streams,
            None,
            None,
            "hi",
            &[],
            false,
            true,
            None,
            Vec::new(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(err, AppError::Invalid(ref m) if m == MSG_NO_WEB));
        let n: i64 = store
            .conn()
            .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        assert!(
            conversations::list_conversations(&store, None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn search_results_unlock_their_pages() {
        let path = vec![
            test_message(Role::User, "look at https://a.example/x.", Vec::new()),
            test_message(
                Role::Assistant,
                "",
                vec![ToolUse {
                    name: "web_search".into(),
                    label: "Searched".into(),
                    output: "1. T\n   https://b.example/page#frag\n   s".into(),
                    ok: true,
                }],
            ),
        ];
        let allowed = allowed_urls(&path);
        assert!(allowed.contains("https://a.example/x"));
        assert!(allowed.contains("https://b.example/page"));
        assert_eq!(allowed.len(), 2);
    }

    #[test]
    fn earlier_results_on_the_branch_are_openable() {
        let path = vec![
            test_message(Role::User, "first", Vec::new()),
            test_message(
                Role::Assistant,
                "",
                vec![
                    ToolUse {
                        name: "web_search".into(),
                        label: "Searched".into(),
                        output: "https://early.example/a".into(),
                        ok: true,
                    },
                    ToolUse {
                        name: "read_folder_file".into(),
                        label: "Read file".into(),
                        output: "see https://file.example/b".into(),
                        ok: true,
                    },
                ],
            ),
            test_message(Role::User, "second", Vec::new()),
            test_message(Role::Assistant, "https://assistant.example/c", Vec::new()),
        ];
        let allowed = allowed_urls(&path);
        assert!(allowed.contains("https://early.example/a"));
        assert!(!allowed.contains("https://file.example/b"));
        assert!(!allowed.contains("https://assistant.example/c"));
        assert_eq!(allowed.len(), 1);
    }

    #[tokio::test]
    async fn fourth_web_call_in_a_round_is_refused() {
        let (_d, store, door) = crate::net::tests::door();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        let calls = (1..=4)
            .map(|i| ToolCall {
                id: format!("c{i}"),
                name: "read_web_page".into(),
                arguments: format!(r#"{{"url":"https://unlisted.example/{i}"}}"#),
            })
            .collect();
        engine
            .push_script(vec![
                StreamEvent::ToolCalls(calls),
                StreamEvent::Done {
                    completion_tokens: 1,
                    length_limited: false,
                },
            ])
            .push_reply("done");
        let mut prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "go",
            &[],
            false,
            true,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        prepared.attach_door(Arc::new(door));
        let reply_id = prepared.result.assistant_message_id;
        run_reply(&store, prepared, &|_| {}).await;
        let saved = conversations::get_message(&store, reply_id).unwrap();
        assert_eq!(saved.tool_uses.len(), 4);
        for used in &saved.tool_uses[..3] {
            assert_eq!(used.output, tools::web::NOT_LISTED);
            assert!(!used.ok);
        }
        assert_eq!(saved.tool_uses[3].output, MSG_TOO_MANY_WEB);
        assert_eq!(saved.tool_uses[3].label, "Tried to use read_web_page");
        assert!(!saved.tool_uses[3].ok);
        assert!(
            crate::store::network_log::list(&store, 10)
                .unwrap()
                .is_empty()
        );
    }

    fn saved_exchange(store: &Store, text: &str) -> (ConversationId, MessageId) {
        let c = titled_page(store);
        let u = conversations::insert_message(store, NewMessage::user(c, None, text)).unwrap();
        let mut reply = NewMessage::user(c, Some(u), "");
        reply.role = Role::Assistant;
        let a = conversations::insert_message(store, reply).unwrap();
        (c, a)
    }

    #[tokio::test]
    async fn regenerate_repeats_web() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096).with_tools(true);
        let streams = Arc::new(ActiveStreams::default());
        let (_c, reply_id) = saved_exchange(&store, "q");
        conversations::update_message_tool_uses(
            &store,
            reply_id,
            &[ToolUse {
                name: "web_search".into(),
                label: "Searched".into(),
                output: "https://a.example/x".into(),
                ok: true,
            }],
        )
        .unwrap();
        engine.push_reply("a2");
        let p = regenerate(&store, &engine, &streams, reply_id)
            .await
            .unwrap();
        run_reply(&store, p, &|_| {}).await;
        let req = engine.requests().last().unwrap().clone();
        let names = tool_names(req.tools.as_ref().unwrap());
        assert!(names.contains(&"web_search".to_string()));

        let (_c2, plain_id) = saved_exchange(&store, "q2");
        engine.push_reply("p2");
        let p = regenerate(&store, &engine, &streams, plain_id)
            .await
            .unwrap();
        run_reply(&store, p, &|_| {}).await;
        let req = engine.requests().last().unwrap().clone();
        if let Some(tools) = &req.tools {
            let names = tool_names(tools);
            assert!(!names.contains(&"web_search".to_string()));
            assert!(!names.contains(&"read_web_page".to_string()));
        }
    }

    async fn page_with_canvas(
        store: &Store,
        engine: &FakeEngine,
        streams: &Arc<ActiveStreams>,
    ) -> (ConversationId, MessageId) {
        let c = titled_page(store);
        engine.push_reply("first answer");
        let first = send_message(
            store,
            engine,
            streams,
            Some(c),
            None,
            "hello",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let first_id = first.result.assistant_message_id;
        run_reply(store, first, &|_| {}).await;
        canvas_store::open(store, c, "Draft", None, "old text here").unwrap();
        (c, first_id)
    }

    fn canvas_attachment() -> NewAttachment {
        NewAttachment {
            filename: "Canvas: Draft".into(),
            extracted_text: "old text here".into(),
            byte_size: 13,
            picture: None,
        }
    }

    fn canvas_reply_script() -> Vec<StreamEvent> {
        vec![
            StreamEvent::Token("Here:\n```\nnew text here!\n```".into()),
            StreamEvent::Done {
                completion_tokens: 8,
                length_limited: false,
            },
        ]
    }

    #[tokio::test]
    async fn a_canvas_reply_updates_the_canvas() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let (c, first_id) = page_with_canvas(&store, &engine, &streams).await;
        engine.push_script(canvas_reply_script());
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            Some(first_id),
            "Update it",
            &[canvas_attachment()],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let reply_id = prepared.result.assistant_message_id;
        run_reply(&store, prepared, &emit).await;

        let cv = canvas_store::get(&store, c).unwrap().unwrap();
        assert_eq!(cv.content, "new text here!");

        let events = events.lock().unwrap().clone();
        let done = events
            .iter()
            .position(|e| e.assistant_message_id == reply_id && e.kind == StreamKind::Done)
            .unwrap();
        assert_eq!(events[done + 1].kind, StreamKind::Canvas);
        assert_eq!(events[done + 1].assistant_message_id, reply_id);

        let req = engine.requests().last().unwrap().clone();
        assert!(req.messages[0].content.contains(canvas::CANVAS_SYSTEM_LINE));

        let thread = get_thread(&store, Some(&engine), c, None).await.unwrap();
        let reply = thread
            .messages
            .iter()
            .find(|m| m.message.id == reply_id)
            .unwrap();
        assert!(reply.canvas);
    }

    #[tokio::test]
    async fn a_stopped_canvas_reply_leaves_the_canvas() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let (c, first_id) = page_with_canvas(&store, &engine, &streams).await;
        engine.push_script(vec![
            StreamEvent::Token("Here:\n```\nnew text here!\n```".into()),
            StreamEvent::Error(MSG_INTERRUPTED.into()),
        ]);
        let events: Arc<Mutex<Vec<ChatStream>>> = Arc::default();
        let emit = {
            let events = events.clone();
            move |e: ChatStream| events.lock().unwrap().push(e)
        };
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            Some(first_id),
            "Update it",
            &[canvas_attachment()],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        let reply_id = prepared.result.assistant_message_id;
        let outcome = run_reply(&store, prepared, &emit).await;
        assert_eq!(outcome.status, MessageStatus::Interrupted);

        let cv = canvas_store::get(&store, c).unwrap().unwrap();
        assert_eq!(cv.content, "old text here");
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .all(|e| e.kind != StreamKind::Canvas)
        );
        let thread = get_thread(&store, Some(&engine), c, None).await.unwrap();
        let reply = thread
            .messages
            .iter()
            .find(|m| m.message.id == reply_id)
            .unwrap();
        assert!(!reply.canvas);
    }

    #[tokio::test]
    async fn no_canvas_line_without_a_canvas_file() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        let streams = Arc::new(ActiveStreams::default());
        let c = titled_page(&store);
        engine.push_reply("ok");
        let prepared = send_message(
            &store,
            &engine,
            &streams,
            Some(c),
            None,
            "hi",
            &[],
            false,
            false,
            None,
            Vec::new(),
        )
        .await
        .unwrap();
        assert!(!prepared.canvas);
        run_reply(&store, prepared, &|_| {}).await;
        let req = engine.requests().last().unwrap().clone();
        assert!(!req.messages[0].content.contains(canvas::CANVAS_SYSTEM_LINE));
    }
}
