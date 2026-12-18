//! The model engine: a llama.cpp server run as a sidecar, behind the `Engine` trait.
//!
//! - `calibrate` times a short reply to measure speed on this PC.
//! - `context` picks the context size for this PC.
//! - `sidecar` starts llama-server on 127.0.0.1 and restarts it if it dies.
//! - `job` (Windows) ties the server to the app's lifetime.
//! - `llama` talks to the running server (localhost only).
//! - `remote` talks to a llama-server on another computer, through `net::NetDoor`;
//!   `remote_code` reads the connection code the notebook prints.
//! - `wire` holds what both clients share: bodies, reply parsing, the stream loop.
//! - `stall` decides when a silent reply stream means a stuck server.
//! - `FakeEngine` is a scripted stand-in for tests.

pub mod builds;
pub mod calibrate;
pub mod context;
#[cfg(windows)]
pub mod job;
pub mod llama;
pub mod remote;
pub mod remote_code;
pub mod router;
pub mod sidecar;
pub(crate) mod stall;
pub(crate) mod wire;

pub use crate::store::conversations::Role;
pub use llama::LlamaEngine;

use crate::error::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// One tool call the model asked for (from the engine stream).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// raw JSON text as the model wrote it
    pub arguments: String,
}

/// One message sent to the model. `Role` is the store's role type; it
/// serializes as "system" / "user" / "assistant", which is what the
/// OpenAI-style chat API expects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
    /// Pictures sent with this message, in attach order. Only a local engine
    /// with a picture add-on loaded can read them; see `wire::messages_json`
    /// for how they go on the wire.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImagePart>,
    /// On an assistant turn: the tools the model asked for in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// `Some(id)`: this message is the result of tool call `id` (sent with role "tool").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

/// One picture in a message: base64 JPEG and the tokens it costs, which
/// was worked out when the picture was attached (`chat::images`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImagePart {
    /// The file name, for the "[picture: name]" stand-in (`pictures_as_text`).
    pub name: String,
    pub jpeg_base64: String,
    pub tokens: u32,
}

impl ChatMessage {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            images: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    /// The result of tool call `call_id`. The role is stored as `Role::User`;
    /// the wire uses `tool_call_id` to send it with role "tool".
    pub fn tool_result(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            tool_call_id: Some(call_id.into()),
            ..Self::new(Role::User, content)
        }
    }

    /// An assistant turn with `content` and the tool calls the model asked for.
    pub fn assistant_calls(content: impl Into<String>, calls: Vec<ToolCall>) -> Self {
        Self {
            tool_calls: calls,
            ..Self::new(Role::Assistant, content)
        }
    }

    /// The same message without its pictures.
    pub fn text_only(&self) -> Self {
        let mut m = self.clone();
        m.images = Vec::new();
        m
    }

    /// The message for an engine that cannot see: each picture becomes a
    /// "[picture: name]" line before the text, so the model at least knows
    /// one was there. A message without pictures is returned as it is.
    pub fn pictures_as_text(&self) -> Self {
        if self.images.is_empty() {
            return self.clone();
        }
        let mut content = String::new();
        for p in &self.images {
            content.push_str("[picture: ");
            content.push_str(&p.name);
            content.push_str("]\n");
        }
        content.push('\n');
        content.push_str(&self.content);
        let mut m = self.clone();
        m.images = Vec::new();
        m.content = content;
        m
    }

    /// Tokens this message's pictures cost, by their stored estimate.
    pub fn image_tokens(&self) -> u32 {
        self.images
            .iter()
            .fold(0u32, |sum, p| sum.saturating_add(p.tokens))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub max_tokens: u32,
    pub temperature: f32,
    pub top_p: f32,
    /// Sent only when set (llama.cpp extensions to the chat API); `None` leaves
    /// the server default.
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
    /// `Some(n)`: the model thinks first, for at most `n` tokens (the engine
    /// then ends the thinking and the model answers). `None`: no thinking.
    pub thinking_budget: Option<u32>,
    /// The OpenAI tools array; sent only when Some.
    pub tools: Option<serde_json::Value>,
}

/// What `Engine::stream` sends while a reply is written.
///
/// Every stream that is not cancelled ends with exactly one `Done` or one
/// `Error`. `Error` carries a plain message fit to show the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    Token(String),
    /// The next piece of the model's thinking (shown apart, never sent back).
    Thinking(String),
    /// The model asked for these tools; comes right before Done.
    ToolCalls(Vec<ToolCall>),
    /// The reply ended. `length_limited`: the engine stopped it at
    /// `max_tokens` (finish_reason "length"), not because it was finished.
    Done {
        completion_tokens: u32,
        length_limited: bool,
    },
    Error(String),
}

/// Shown when the engine connection drops or the server exits mid-reply.
pub const MSG_INTERRUPTED: &str = "The model stopped while writing this reply. Try again.";

#[async_trait]
pub trait Engine: Send + Sync {
    /// Context window the engine was started with, in tokens.
    fn context_size(&self) -> u32;

    /// The engine was started with a picture add-on and can read pictures.
    fn sees_pictures(&self) -> bool {
        false
    }

    /// The model's chat template supports tool calls.
    async fn uses_tools(&self) -> bool {
        false
    }

    async fn count_tokens(&self, text: &str) -> Result<u32>;

    /// Tokens the messages take once the model's chat template is applied.
    async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32>;

    /// Streams a reply into `tx`.
    ///
    /// - Success: `Token`s then `Done`; returns `Ok(())`.
    /// - Failure (engine down, bad response, connection dropped or the server
    ///   exited mid-reply): sends `StreamEvent::Error(plain message)` as the
    ///   last event *and* returns `Err`. Callers may rely on the events alone.
    /// - Cancelled through `cancel` (or `tx`'s receiver dropped): the request
    ///   is dropped, nothing more is sent, and it returns `Err(AppError::Cancelled)`.
    ///
    /// Never hangs on a dead server and never panics.
    async fn stream(
        &self,
        req: ChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<()>;
}

/// Gives the chat service the engine that answers a page. The app's
/// `router::PageEngines` loads the page's model if needed; tests use a
/// `FakeEngine`, which answers every page.
#[async_trait]
pub trait EngineSource: Send + Sync {
    /// The engine for `page` (`None`: a page not created yet, which uses the
    /// default model). Call it while holding `page`'s stream slot, so the
    /// engine counts as in use by that page until the slot is freed.
    async fn engine_for(
        &self,
        page: Option<crate::store::conversations::ConversationId>,
    ) -> Result<std::sync::Arc<dyn Engine>>;
}

/// One running engine answers every page (tests and tools with a single
/// engine, no router).
#[async_trait]
impl<E: Engine + 'static> EngineSource for std::sync::Arc<E> {
    async fn engine_for(
        &self,
        _page: Option<crate::store::conversations::ConversationId>,
    ) -> Result<std::sync::Arc<dyn Engine>> {
        Ok(self.clone())
    }
}

#[cfg(any(test, feature = "test-util"))]
mod fake;
#[cfg(any(test, feature = "test-util"))]
pub use fake::FakeEngine;
