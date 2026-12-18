//! A llama.cpp `llama-server` on another computer (for example the Kaggle
//! notebook), used as an `Engine`.
//!
//! Every request goes through `net::NetDoor` (purpose "Remote engine"), which
//! logs it by host, refuses redirects, enforces the address rules and holds
//! the activity guard; this file never holds an HTTP client. Bodies, reply
//! parsing, token counting and the stream loop are shared with the local
//! engine (`engine::wire`), so a remote page condenses, warns and limits
//! exactly as a local one does.
//!
//! - `/props` gives the context size (the server's only: the local context
//!   setting does not apply, spec section 7.4) and `/v1/models` the model
//!   name. Both are read on `connect`.
//! - `count_tokens` uses `/tokenize`; `count_chat_tokens` uses
//!   `/apply-template` then `/tokenize`; `stream` uses
//!   `/v1/chat/completions` with server-sent events.
//! - Silence before the first token is judged by prompt work, after it by
//!   the 120 s idle limit (`StallPolicy::REMOTE`).
//!
//! Errors are the plain sentences below. Server text, the address's path and
//! the key never reach a message; raw server text goes to the diagnostics
//! log only, with the key blanked out.

use super::stall::StallPolicy;
use super::wire::{self, Chunk, ChunkSource, Wire, snippet};
use super::{ChatMessage, ChatRequest, Engine, StreamEvent};
use crate::engine::llama::{DiagLog, push_log};
use crate::error::{AppError, Result};
use crate::net::remote::{NetStream, RemoteFailure, RemoteReply, StreamRead, check_remote_url};
use crate::net::{NetDoor, Purpose, Secret};
use async_trait::async_trait;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use url::Url;

pub const MSG_UNREACHABLE: &str = "Your remote engine isn't reachable. It may have stopped. Start it again, or switch this page to a model on this computer.";
pub const MSG_BAD_KEY: &str =
    "Your remote engine didn't accept the key. Paste a new connection code.";
pub const MSG_NOT_COMPATIBLE: &str = "That address isn't a Nart-compatible engine.";
const MSG_LOADING: &str = "Your remote engine is still loading its model. Try again in a moment.";
const MSG_FAILED: &str = "Your remote engine could not answer. Try again.";
const MSG_REPLY_FAILED: &str = "Your remote engine could not finish this reply. Try again.";

/// Largest `/props` or `/v1/models` answer read (a chat template is a few KB).
const SMALL_JSON_MAX: usize = 1024 * 1024;
/// Largest `/tokenize` or `/apply-template` answer read: a full 128k-token
/// context as JSON numbers or text stays well under this.
const LARGE_JSON_MAX: usize = 16 * 1024 * 1024;
/// Longest model name kept from the server.
const MODEL_NAME_MAX: usize = 200;

pub struct RemoteEngine {
    door: Arc<NetDoor>,
    /// The engine's base address (path `/`).
    base: Url,
    key: Secret,
    lan_http: bool,
    context_size: u32,
    model: String,
    /// `/props` says the model's chat template supports tool calls.
    tools: bool,
    log: DiagLog,
    stall: StallPolicy,
    /// One reply at a time, as locally: a request queued behind another
    /// never counts its wait as silence.
    generation: Semaphore,
}

impl std::fmt::Debug for RemoteEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteEngine")
            .field("host", &self.host())
            .field("model", &self.model)
            .field("context_size", &self.context_size)
            .field("lan_http", &self.lan_http)
            .finish_non_exhaustive()
    }
}

impl RemoteEngine {
    /// Checks the address, then reads `/props` and `/v1/models`.
    pub async fn connect(url: &Url, key: Secret, door: Arc<NetDoor>) -> Result<Self> {
        // A short key is no protection, and an empty one would make the log
        // redaction (`replace(key, ..)`) mangle every line.
        if key.expose().chars().count() < super::remote_code::MIN_KEY_CHARS {
            return Err(super::remote_code::CodeError::ShortKey.into());
        }
        let checked = check_remote_url(url).map_err(|r| AppError::Invalid(r.message().into()))?;
        // Only the scheme, host and port are kept; the paths are the engine's.
        let base = url
            .join("/")
            .map_err(|_| AppError::Invalid(MSG_NOT_COMPATIBLE.into()))?;
        let mut e = RemoteEngine {
            door,
            base,
            key,
            lan_http: checked.lan_http,
            context_size: 0,
            model: String::new(),
            tools: false,
            log: Arc::new(Mutex::new(VecDeque::new())),
            stall: StallPolicy::REMOTE,
            generation: Semaphore::new(1),
        };
        let props = e.get_json("/props").await?;
        let n_ctx = props["default_generation_settings"]["n_ctx"]
            .as_u64()
            .or_else(|| props["n_ctx"].as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0);
        let Some(n_ctx) = n_ctx else {
            e.diag("remote /props answer had no context size".into());
            return Err(e.unreadable());
        };
        let models = e.get_json("/v1/models").await?;
        let Some(model) = models["data"][0]["id"].as_str().and_then(clean_model_name) else {
            e.diag("remote /v1/models answer had no model".into());
            return Err(e.unreadable());
        };
        e.context_size = n_ctx;
        e.model = model;
        e.tools = props["chat_template_caps"]["supports_tool_calls"]
            .as_bool()
            .unwrap_or(false);
        Ok(e)
    }

    /// Every silence, prompt or reply, limited to `d`.
    #[cfg(test)]
    fn with_idle_timeout(mut self, d: Duration) -> Self {
        self.stall = StallPolicy {
            idle: d,
            per_token: Duration::ZERO,
            cap: d,
        };
        self
    }

    fn endpoint(&self, path: &str) -> Result<Url> {
        self.base
            .join(path)
            .map_err(|_| AppError::Engine(MSG_NOT_COMPATIBLE.into()))
    }

    async fn get_json(&self, path: &str) -> Result<Value> {
        let r = self
            .door
            .get_remote(
                &self.endpoint(path)?,
                Purpose::RemoteEngine,
                &self.key,
                SMALL_JSON_MAX,
            )
            .await;
        self.read_json(path, r)
    }

    /// The JSON of a successful answer, or the plain error for anything else.
    fn read_json(
        &self,
        path: &str,
        r: std::result::Result<RemoteReply, RemoteFailure>,
    ) -> Result<Value> {
        let reply = r.map_err(|f| self.failure(path, f))?;
        let text = String::from_utf8_lossy(&reply.body);
        if !(200..300).contains(&reply.status) {
            return Err(self.status_error(path, reply.status, &text));
        }
        serde_json::from_str(&text).map_err(|e| {
            self.diag(format!(
                "remote {path} sent unreadable JSON ({e}): {}",
                snippet(&text)
            ));
            self.unreadable()
        })
    }

    /// The plain error for a request that got no usable answer.
    fn failure(&self, path: &str, f: RemoteFailure) -> AppError {
        self.diag(format!("remote {path} failed: {f:?}"));
        match f {
            RemoteFailure::Refused(r) => AppError::Invalid(r.message().into()),
            RemoteFailure::Unreachable | RemoteFailure::TimedOut | RemoteFailure::Dropped => {
                AppError::Engine(MSG_UNREACHABLE.into())
            }
            RemoteFailure::Redirected | RemoteFailure::TooBig => {
                AppError::Engine(MSG_NOT_COMPATIBLE.into())
            }
            RemoteFailure::Internal(e) => e,
        }
    }

    /// Logs the raw answer and returns the plain error for an error status.
    fn status_error(&self, path: &str, status: u16, body: &str) -> AppError {
        self.diag(format!(
            "remote {path} answered {status}: {}",
            snippet(body)
        ));
        AppError::Engine(status_message(status, body).into())
    }

    async fn start_stream(&self, body: Value, header_wait: Duration) -> Result<RemoteBody> {
        const PATH: &str = "/v1/chat/completions";
        let r = self
            .door
            .post_stream(
                &self.endpoint(PATH)?,
                Purpose::RemoteEngine,
                &self.key,
                &body,
                header_wait,
            )
            .await;
        let s = r.map_err(|f| self.failure(PATH, f))?;
        if !(200..300).contains(&s.status()) {
            let status = s.status();
            let text = s.read_truncated(crate::net::remote::ERROR_BODY_MAX).await;
            return Err(self.status_error(PATH, status, &String::from_utf8_lossy(&text)));
        }
        Ok(RemoteBody(s))
    }

    /// The model the engine serves, as `/v1/models` names it.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Plain http on the local network: show the warning.
    pub fn lan_http(&self) -> bool {
        self.lan_http
    }

    /// The engine's host name, for display.
    pub fn host(&self) -> String {
        self.base.host_str().unwrap_or("unknown").to_string()
    }

    /// The most recent diagnostic lines (raw server errors, key blanked).
    pub fn recent_log(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

#[async_trait]
impl Engine for RemoteEngine {
    fn context_size(&self) -> u32 {
        self.context_size
    }

    async fn uses_tools(&self) -> bool {
        self.tools
    }

    async fn count_tokens(&self, text: &str) -> Result<u32> {
        wire::count_tokens(self, text).await
    }

    async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32> {
        let mapped: Vec<ChatMessage> = msgs.iter().map(ChatMessage::pictures_as_text).collect();
        wire::count_chat_tokens(self, &mapped).await
    }

    async fn stream(
        &self,
        req: ChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let messages = req
            .messages
            .iter()
            .map(ChatMessage::pictures_as_text)
            .collect();
        let req = ChatRequest { messages, ..req };
        wire::stream_reply(
            self,
            &self.generation,
            self.stall,
            req,
            tx,
            cancel,
            |body, wait| self.start_stream(body, wait),
        )
        .await
    }
}

#[async_trait]
impl Wire for RemoteEngine {
    async fn post_json(&self, path: &str, body: &Value) -> Result<Value> {
        let r = self
            .door
            .post_json(
                &self.endpoint(path)?,
                Purpose::RemoteEngine,
                &self.key,
                body,
                LARGE_JSON_MAX,
            )
            .await;
        self.read_json(path, r)
    }

    fn diag(&self, line: String) {
        push_log(&self.log, line.replace(self.key.expose(), "<redacted>"));
    }

    fn unreadable(&self) -> AppError {
        AppError::Engine(MSG_NOT_COMPATIBLE.into())
    }

    fn interrupted(&self) -> &'static str {
        MSG_UNREACHABLE
    }

    fn reply_failed(&self) -> &'static str {
        MSG_REPLY_FAILED
    }

    /// Nothing to restart on this side; the reply ends with `MSG_UNREACHABLE`.
    fn report_hang(&self) {}
}

/// The remote reply body, read through the door with a silence limit per read.
struct RemoteBody(NetStream);

#[async_trait]
impl ChunkSource for RemoteBody {
    async fn next(&mut self, limit: Duration) -> Chunk {
        match self.0.next_chunk(limit).await {
            StreamRead::Data(b) => Chunk::Data(b),
            StreamRead::End | StreamRead::Dropped => Chunk::End,
            StreamRead::Idle => Chunk::Idle,
        }
    }
}

/// A plain message for an error status. The raw body is only read to
/// recognise a context overflow or a server still loading its model.
fn status_message(status: u16, body: &str) -> &'static str {
    if wire::is_context_overflow(status, body) {
        return wire::MSG_TOO_LONG;
    }
    let loading = || {
        serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(str::to_lowercase))
            .is_some_and(|m| m.contains("loading"))
    };
    match status {
        401 | 403 => MSG_BAD_KEY,
        404 | 405 => MSG_NOT_COMPATIBLE,
        503 if loading() => MSG_LOADING,
        // Gateway errors: the tunnel is up but the engine behind it is gone
        // (Cloudflare uses 52x and 530).
        502..=504 | 520..=530 => MSG_UNREACHABLE,
        _ => MSG_FAILED,
    }
}

/// A model name fit to show: trimmed, no control characters, not too long.
fn clean_model_name(raw: &str) -> Option<String> {
    let name: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MODEL_NAME_MAX)
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engine::Role;
    use crate::net::tests::door;
    use crate::store::Store;
    use crate::store::network_log::{self, NetLogEntry};
    use httpmock::prelude::*;
    use serde_json::json;

    pub(crate) const TOKEN: &str = "SENTINEL-KEY-0123456789abcdefghijklmnopqrstu";
    pub(crate) const MODEL: &str = "qwen2.5-32b-instruct-q4_k_m.gguf";

    fn key() -> Secret {
        Secret::new(TOKEN)
    }

    pub(crate) fn auth() -> String {
        format!("Bearer {TOKEN}")
    }

    pub(crate) fn sse(parts: &[Value]) -> String {
        parts
            .iter()
            .map(|p| format!("data: {p}\n\n"))
            .collect::<String>()
            + "data: [DONE]\n\n"
    }

    pub(crate) fn token(t: &str) -> Value {
        json!({"choices":[{"index":0,"finish_reason":null,"delta":{"content":t}}]})
    }

    /// A fake llama-server: props, models, tokenize, apply-template and a
    /// streamed chat reply, all behind the key.
    pub(crate) async fn fake_llama(server: &MockServer) {
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/props")
                    .header("authorization", auth());
                then.status(200).json_body(json!({
                    "default_generation_settings": {"n_ctx": 16384, "params": {}},
                    "total_slots": 1,
                    "model_path": "/kaggle/working/models/model.gguf",
                    "chat_template": "{{ messages }}",
                }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(GET)
                    .path("/v1/models")
                    .header("authorization", auth());
                then.status(200).json_body(json!({
                    "object": "list",
                    "data": [{"id": MODEL, "object": "model", "owned_by": "llamacpp"}],
                }));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/apply-template")
                    .header("authorization", auth())
                    .json_body_includes(r#"{"chat_template_kwargs":{"enable_thinking":false}}"#);
                then.status(200)
                    .json_body(json!({"prompt": "<|im_start|>user\nhi<|im_end|>"}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/tokenize")
                    .header("authorization", auth())
                    .body_includes("im_start");
                then.status(200)
                    .json_body(json!({"tokens": [1, 2, 3, 4, 5, 6, 7]}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/tokenize")
                    .header("authorization", auth())
                    .json_body(json!({"content": "hello world"}));
                then.status(200).json_body(json!({"tokens": [15339, 1917]}));
            })
            .await;
        server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/v1/chat/completions")
                    .header("authorization", auth())
                    .json_body_includes(r#"{"stream":true,"return_progress":true}"#);
                then.status(200)
                    .header("content-type", "text/event-stream")
                    .body(sse(&[
                        json!({"choices":[],"prompt_progress":{"total":9,"cache":0,"processed":9,"time_ms":1}}),
                        token("Hel"),
                        token("lo"),
                        json!({"choices":[{"index":0,"finish_reason":"stop","delta":{}}]}),
                        json!({"choices":[],"usage":{"completion_tokens":2}}),
                    ]));
            })
            .await;
    }

    fn base(server: &MockServer) -> Url {
        Url::parse(&server.base_url()).unwrap()
    }

    fn req() -> ChatRequest {
        ChatRequest {
            messages: vec![ChatMessage::new(Role::User, "hi")],
            max_tokens: 64,
            temperature: 0.7,
            top_p: 0.9,
            top_k: None,
            min_p: None,
            repeat_penalty: None,
            thinking_budget: None,
            tools: None,
        }
    }

    async fn collect(e: &RemoteEngine) -> (Vec<StreamEvent>, Result<()>) {
        let (tx, mut rx) = mpsc::channel(64);
        let r = tokio::time::timeout(
            Duration::from_secs(20),
            e.stream(req(), tx, CancellationToken::new()),
        )
        .await
        .expect("stream must not hang");
        let mut out = vec![];
        while let Some(ev) = rx.recv().await {
            out.push(ev);
        }
        (out, r)
    }

    fn rows(store: &Arc<Store>) -> Vec<NetLogEntry> {
        network_log::list(store, 50).unwrap()
    }

    fn msg(r: Result<RemoteEngine>) -> String {
        match r {
            Ok(e) => panic!("connected: {e:?}"),
            Err(e) => e.to_string(),
        }
    }

    #[tokio::test]
    async fn remote_stream_goes_through_door_and_logs_host_only() {
        let (_d, store, door) = door();
        let door = Arc::new(door);
        let server = MockServer::start_async().await;
        fake_llama(&server).await;
        let e = RemoteEngine::connect(&base(&server), key(), door.clone())
            .await
            .unwrap();
        assert_eq!(e.model(), MODEL);
        let (ev, r) = collect(&e).await;
        assert!(r.is_ok(), "{ev:?}");
        assert_eq!(
            ev,
            vec![
                StreamEvent::Token("Hel".into()),
                StreamEvent::Token("lo".into()),
                StreamEvent::Done {
                    completion_tokens: 2,
                    length_limited: false
                },
            ]
        );
        // props, models, chat: one row each, host and purpose only.
        let rows = rows(&store);
        assert_eq!(rows.len(), 3, "{rows:?}");
        for row in &rows {
            assert_eq!(row.host, "127.0.0.1");
            assert_eq!(row.purpose, "Remote engine");
            let all = format!("{row:?}");
            for banned in [TOKEN, "props", "models", "chat", "/v1", "completions"] {
                assert!(!all.contains(banned), "{banned} in {all}");
            }
        }
        // The key is nowhere else to be seen either.
        assert!(!format!("{e:?}").contains(TOKEN));
        assert!(e.recent_log().iter().all(|l| !l.contains(TOKEN)));
        assert_eq!(door.active(), 0);
    }

    #[tokio::test]
    async fn remote_counts_tokens_with_server_tokenizer() {
        let (_d, store, door) = door();
        let server = MockServer::start_async().await;
        fake_llama(&server).await;
        let e = RemoteEngine::connect(&base(&server), key(), Arc::new(door))
            .await
            .unwrap();
        // The context size is the server's, from /props.
        assert_eq!(e.context_size(), 16384);
        // Two tokens by the server's tokenizer, not a local estimate.
        assert_eq!(e.count_tokens("hello world").await.unwrap(), 2);
        // The template is applied on the server, then tokenized there.
        let msgs = [ChatMessage::new(Role::User, "hi")];
        assert_eq!(e.count_chat_tokens(&msgs).await.unwrap(), 7);
        // props, models, tokenize, apply-template, tokenize.
        assert_eq!(rows(&store).len(), 5);
    }

    #[tokio::test]
    async fn remote_reads_tool_support_from_props() {
        async fn connect_with_props(caps: Option<Value>) -> RemoteEngine {
            let (_d, _s, door) = door();
            let server = MockServer::start_async().await;
            let mut props = json!({"default_generation_settings": {"n_ctx": 16384}});
            if let Some(caps) = caps {
                props["chat_template_caps"] = caps;
            }
            server
                .mock_async(|when, then| {
                    when.method(GET)
                        .path("/props")
                        .header("authorization", auth());
                    then.status(200).json_body(props);
                })
                .await;
            server
                .mock_async(|when, then| {
                    when.method(GET)
                        .path("/v1/models")
                        .header("authorization", auth());
                    then.status(200).json_body(json!({
                        "object": "list",
                        "data": [{"id": MODEL, "object": "model", "owned_by": "llamacpp"}],
                    }));
                })
                .await;
            RemoteEngine::connect(&base(&server), key(), Arc::new(door))
                .await
                .unwrap()
        }
        let with = connect_with_props(Some(json!({"supports_tool_calls": true}))).await;
        assert!(with.uses_tools().await);
        let without = connect_with_props(None).await;
        assert!(!without.uses_tools().await);
    }

    #[tokio::test]
    async fn remote_redirect_refused() {
        let (_d, store, door) = door();
        let elsewhere = MockServer::start_async().await;
        fake_llama(&elsewhere).await;
        let server = MockServer::start_async().await;
        let target = elsewhere.url("/props");
        server
            .mock_async(|when, then| {
                when.any_request();
                then.status(307).header("location", &target);
            })
            .await;
        let m = msg(RemoteEngine::connect(&base(&server), key(), Arc::new(door)).await);
        assert_eq!(m, MSG_NOT_COMPATIBLE);
        let rows = rows(&store);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, 307);
        // The key never went to the other address.
        assert!(rows.iter().all(|r| r.host == "127.0.0.1"));
        let got_there = elsewhere
            .mock_async(|when, then| {
                when.any_request();
                then.status(500);
            })
            .await;
        assert_eq!(got_there.calls_async().await, 0);
    }

    #[tokio::test]
    async fn remote_401_is_plain() {
        let (_d, _s, door) = door();
        let door = Arc::new(door);
        let raw = r#"{"error":{"code":401,"message":"Invalid API Key RAWSERVERTEXT","type":"authentication_error"}}"#;
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.any_request();
                then.status(401).body(raw);
            })
            .await;
        let m = msg(RemoteEngine::connect(&base(&server), key(), door.clone()).await);
        assert_eq!(m, MSG_BAD_KEY);

        // A key that stops working after connecting: every call says so.
        let ok = MockServer::start_async().await;
        ok.mock_async(|when, then| {
            when.method(POST);
            then.status(401).body(raw);
        })
        .await;
        fake_llama(&ok).await;
        let e = RemoteEngine::connect(&base(&ok), key(), door.clone())
            .await
            .unwrap();
        let err = e.count_tokens("hello").await.unwrap_err();
        assert_eq!(err.to_string(), MSG_BAD_KEY);
        let (ev, r) = collect(&e).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_BAD_KEY.into())]);
        assert!(r.is_err());
        assert!(e.recent_log().iter().any(|l| l.contains("RAWSERVERTEXT")));
    }

    #[tokio::test]
    async fn remote_unreachable_and_not_llama_are_plain() {
        let (_d, store, door) = door();
        let door = Arc::new(door);
        let dead = Url::parse("http://127.0.0.1:1/").unwrap();
        assert_eq!(
            msg(RemoteEngine::connect(&dead, key(), door.clone()).await),
            MSG_UNREACHABLE
        );

        // A web server that is not llama-server.
        let web = MockServer::start_async().await;
        web.mock_async(|when, then| {
            when.any_request();
            then.status(404)
                .body("<html>Not Found /props SECRETPATH</html>");
        })
        .await;
        let m = msg(RemoteEngine::connect(&base(&web), key(), door.clone()).await);
        assert_eq!(m, MSG_NOT_COMPATIBLE);

        // Something that answers 200 with the wrong shape.
        let odd = MockServer::start_async().await;
        odd.mock_async(|when, then| {
            when.path("/props");
            then.status(200).json_body(json!({"hello": "world"}));
        })
        .await;
        let m = msg(RemoteEngine::connect(&base(&odd), key(), door.clone()).await);
        assert_eq!(m, MSG_NOT_COMPATIBLE);

        // A tunnel whose engine is gone (Cloudflare answers 530).
        let gone = MockServer::start_async().await;
        gone.mock_async(|when, then| {
            when.any_request();
            then.status(530).body("error code: 1033");
        })
        .await;
        let m = msg(RemoteEngine::connect(&base(&gone), key(), door.clone()).await);
        assert_eq!(m, MSG_UNREACHABLE);

        // http to a public host is refused before anything is sent.
        let before = rows(&store).len();
        let public = Url::parse("http://example.com/").unwrap();
        let err = RemoteEngine::connect(&public, key(), door.clone())
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Invalid(m) if m.contains("https")),
            "{err:?}"
        );
        assert_eq!(rows(&store).len(), before);
    }

    #[tokio::test]
    async fn remote_drop_mid_reply_keeps_the_tokens_and_says_unreachable() {
        let (_d, _s, door) = door();
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/v1/chat/completions");
                then.status(200)
                    .header("content-type", "text/event-stream")
                    .body(format!("data: {}\n\n", token("partial")));
            })
            .await;
        fake_llama(&server).await;
        let e = RemoteEngine::connect(&base(&server), key(), Arc::new(door))
            .await
            .unwrap();
        let (ev, r) = collect(&e).await;
        assert_eq!(
            ev,
            vec![
                StreamEvent::Token("partial".into()),
                StreamEvent::Error(MSG_UNREACHABLE.into())
            ]
        );
        assert!(r.is_err());
    }

    /// A remote engine at `port` without the connect round trip, so a raw
    /// socket can play the chat answer.
    fn engine_at(port: u16, door: Arc<NetDoor>) -> RemoteEngine {
        RemoteEngine {
            door,
            base: Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
            key: key(),
            lan_http: false,
            context_size: 4096,
            model: MODEL.into(),
            tools: false,
            log: Arc::new(Mutex::new(VecDeque::new())),
            stall: StallPolicy::REMOTE,
            generation: Semaphore::new(1),
        }
    }

    #[tokio::test]
    async fn remote_silence_after_a_token_ends_the_reply_plainly() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 8192];
            let _ = s.read(&mut buf).await;
            let first = format!("data: {}\n\n", token("partial"));
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{first}\r\n",
                first.len()
            );
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.flush().await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let (_d, _s, door) = door();
        let door = Arc::new(door);
        let e = engine_at(port, door.clone()).with_idle_timeout(Duration::from_millis(300));
        let t0 = std::time::Instant::now();
        let (ev, r) = collect(&e).await;
        assert_eq!(
            ev,
            vec![
                StreamEvent::Token("partial".into()),
                StreamEvent::Error(MSG_UNREACHABLE.into())
            ]
        );
        assert!(r.is_err());
        assert!(t0.elapsed() < Duration::from_secs(5));
        assert!(e.recent_log().iter().any(|l| l.contains("went silent")));
        assert_eq!(door.active(), 0);
    }

    // The process-wide logger is held for the whole test on purpose: no other
    // logging test may swap it while these requests run.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_release_log_never_holds_the_key_or_the_path() {
        use crate::logging::{self, LOG_NAME};
        let _g = logging::tests::GLOBAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        logging::tests::reset();
        let dir = tempfile::tempdir().unwrap();
        logging::init(dir.path());
        let (_d, _s, door) = door();
        let door = Arc::new(door);
        // Unreachable: the door logs the failure.
        let dead = Url::parse("http://127.0.0.1:1/").unwrap();
        let e1 = RemoteEngine::connect(&dead, key(), door.clone())
            .await
            .unwrap_err();
        // A redirect: logged, not followed.
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.any_request();
                then.status(307)
                    .header("location", format!("http://127.0.0.1:1/x?k={TOKEN}"));
            })
            .await;
        let e2 = RemoteEngine::connect(&base(&server), key(), door.clone())
            .await
            .unwrap_err();
        // Sending an error to the window logs its cause too.
        for e in [&e1, &e2] {
            let _ = serde_json::to_value(e).unwrap();
        }
        let text = std::fs::read_to_string(dir.path().join(LOG_NAME)).unwrap();
        logging::tests::reset();
        assert!(
            text.contains("remote engine at 127.0.0.1"),
            "premise: the failures were logged: {text}"
        );
        for banned in [TOKEN, "/props", "props", "/v1", "Bearer", "k="] {
            assert!(!text.contains(banned), "{banned} in the log: {text}");
        }
    }

    #[tokio::test]
    async fn connect_refuses_an_empty_or_short_key_before_any_request() {
        let (_d, store, door) = door();
        let door = Arc::new(door);
        let server = MockServer::start_async().await;
        fake_llama(&server).await;
        for short in [
            "",
            "a",
            &"k".repeat(crate::engine::remote_code::MIN_KEY_CHARS - 1),
        ] {
            let err = RemoteEngine::connect(&base(&server), Secret::new(short), door.clone())
                .await
                .unwrap_err();
            assert_eq!(
                err.to_string(),
                crate::engine::remote_code::CodeError::ShortKey.message()
            );
        }
        // Nothing was sent.
        assert!(rows(&store).is_empty());
    }

    #[tokio::test]
    async fn an_endless_line_from_the_engine_fails_the_reply_plainly() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 8192];
            let _ = s.read(&mut buf).await;
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            let _ = s.write_all(head.as_bytes()).await;
            // A line with no end: 4 MB of it, in 64 KB pieces.
            let piece = vec![b'x'; 64 * 1024];
            for _ in 0..64 {
                let c = format!("{:x}\r\n", piece.len());
                if s.write_all(c.as_bytes()).await.is_err()
                    || s.write_all(&piece).await.is_err()
                    || s.write_all(b"\r\n").await.is_err()
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let (_d, _s, door) = door();
        let door = Arc::new(door);
        let e = engine_at(port, door.clone());
        let (ev, r) = collect(&e).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_REPLY_FAILED.into())]);
        assert!(r.is_err());
        assert!(e.recent_log().iter().any(|l| l.contains("too long")));
        assert_eq!(door.active(), 0);
    }

    #[test]
    fn remote_silence_counts_as_a_hang_only_after_the_first_token() {
        let p = StallPolicy::REMOTE;
        assert_eq!(p.idle, Duration::from_secs(120));
        // Before the first token the wait grows with the prompt, never
        // shorter than the idle limit.
        assert!(p.for_tokens(2048) > p.idle);
        assert_eq!(p.for_tokens(0), p.idle);
    }
}
