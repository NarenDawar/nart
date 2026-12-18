//! Client for the local llama-server sidecar.
//!
//! This file holds the engine's own `reqwest::Client`, which is allowed
//! outside `net::NetDoor` (see `scripts/check-no-direct-http.ps1`) because it
//! can only reach `127.0.0.1`: the host is a constant, `new` asserts it, the
//! client ignores system proxies and follows no redirects.
//!
//! Request bodies, reply parsing, token counting and the stream loop are
//! shared with the remote engine (`engine::wire`); this file only moves the
//! bytes.
//!
//! User-facing messages are always plain sentences; the server's own error
//! text goes to the diagnostics log (`recent_log`), never into user copy.

use super::stall::StallPolicy;
use super::wire::{self, Chunk, ChunkSource, Wire, snippet};
use super::{ChatMessage, ChatRequest, Engine, MSG_INTERRUPTED, StreamEvent};
use crate::error::{AppError, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::Value;
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

/// The only host the engine client may talk to.
pub const ENGINE_HOST: &str = "127.0.0.1";

/// How long a request waits for a starting or restarting engine.
const READY_WAIT: Duration = Duration::from_secs(120);
/// Per-request limit for the small tokenize / template calls.
const SHORT_TIMEOUT: Duration = Duration::from_secs(30);
/// Lines kept in the diagnostics log.
const LOG_LINES: usize = 80;

pub(crate) const MSG_GAVE_UP: &str =
    "The model stopped working and could not be restarted. Try again, or restart the app.";
const MSG_NOT_RESPONDING: &str = "The model is not responding right now. Try again in a moment.";
const MSG_UNREADABLE: &str = "The model sent an answer this app could not read. Try again.";
const MSG_REPLY_FAILED: &str = "The model could not finish this reply. Try again.";

/// Shared ring buffer of diagnostic lines (server output, raw server errors).
pub(crate) type DiagLog = Arc<Mutex<VecDeque<String>>>;

pub(crate) fn push_log(log: &DiagLog, line: impl Into<String>) {
    let mut l = log.lock().unwrap_or_else(|e| e.into_inner());
    if l.len() == LOG_LINES {
        l.pop_front();
    }
    l.push_back(line.into());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    /// Starting or restarting; requests wait.
    Starting,
    Ready,
    /// The supervisor gave up or was stopped; requests fail at once.
    Unavailable,
}

pub struct LlamaEngine {
    client: reqwest::Client,
    port: AtomicU16,
    api_key: String,
    context_size: u32,
    /// Started with a picture add-on, so it can read pictures.
    vision: bool,
    state: watch::Sender<EngineState>,
    log: DiagLog,
    /// How long a reply may stay silent (see `engine::stall`).
    stall: StallPolicy,
    /// One generation at a time: the server has a single slot (`-np 1`), and
    /// a request queued behind another must not count its wait as silence.
    generation: tokio::sync::Semaphore,
    /// Set when the only running reply went silent; the supervisor then
    /// restarts the stuck server.
    hung: std::sync::atomic::AtomicBool,
    /// Whether `/props` says the model's chat template supports tool calls,
    /// read once and cached after a successful read.
    tools: tokio::sync::OnceCell<bool>,
}

impl LlamaEngine {
    /// A client for a llama-server on `127.0.0.1:port`. Starts in `Ready`.
    pub fn new(port: u16, api_key: String, context_size: u32) -> Self {
        let host: Ipv4Addr = ENGINE_HOST.parse().expect("engine host is an IPv4 address");
        assert!(
            host == Ipv4Addr::LOCALHOST,
            "the engine client may only reach 127.0.0.1"
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("engine http client builds");
        let (state, _) = watch::channel(EngineState::Ready);
        Self {
            client,
            port: AtomicU16::new(port),
            api_key,
            context_size,
            vision: false,
            state,
            log: Arc::new(Mutex::new(VecDeque::new())),
            stall: StallPolicy::DEFAULT,
            generation: tokio::sync::Semaphore::new(1),
            hung: std::sync::atomic::AtomicBool::new(false),
            tools: tokio::sync::OnceCell::new(),
        }
    }

    pub fn with_vision(mut self, on: bool) -> Self {
        self.vision = on;
        self
    }

    /// Records that the server stopped answering a reply it was writing.
    pub(crate) fn report_hang(&self) {
        self.hung.store(true, Ordering::SeqCst);
    }

    /// Whether a hang was reported since the last call (and clears it).
    pub(crate) fn take_hang(&self) -> bool {
        self.hung.swap(false, Ordering::SeqCst)
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> EngineState {
        *self.state.borrow()
    }

    /// The most recent diagnostic lines: server output and raw server errors.
    pub fn recent_log(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    pub(crate) fn log(&self) -> &DiagLog {
        &self.log
    }

    /// Used by the supervisor when it restarts the server on a new port.
    /// A restart serves the same model, so the cached `/props` answer holds.
    pub(crate) fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    pub(crate) fn set_state(&self, s: EngineState) {
        self.state.send_replace(s);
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

    fn url(&self, path: &str) -> String {
        format!("http://{ENGINE_HOST}:{}{path}", self.port())
    }

    /// `GET /health` answered 200 (the model is loaded). No key needed.
    pub(crate) async fn health_ok(&self) -> bool {
        match self
            .client
            .get(self.url("/health"))
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            Ok(r) => r.status().is_success(),
            Err(_) => false,
        }
    }

    /// Reads whether `/props` says the chat template supports tool calls.
    /// `None` when the answer could not be read (so nothing is cached).
    async fn read_tool_support(&self) -> Option<bool> {
        let r = self
            .client
            .get(self.url("/props"))
            .bearer_auth(&self.api_key)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .ok()?;
        if !r.status().is_success() {
            return None;
        }
        let text = r.text().await.ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        Some(
            v["chat_template_caps"]["supports_tool_calls"]
                .as_bool()
                .unwrap_or(false),
        )
    }

    /// Waits while the engine is starting; fails if it is unavailable.
    async fn ready(&self) -> Result<()> {
        let mut rx = self.state.subscribe();
        let waited =
            tokio::time::timeout(READY_WAIT, rx.wait_for(|s| *s != EngineState::Starting)).await;
        match waited {
            Ok(Ok(s)) if *s == EngineState::Ready => Ok(()),
            Ok(_) => Err(AppError::EngineUnavailable(MSG_GAVE_UP.into())),
            Err(_) => Err(AppError::Engine(MSG_NOT_RESPONDING.into())),
        }
    }

    /// Logs the raw error and returns the plain message for an error status.
    fn status_error(&self, path: &str, status: u16, body: &str) -> AppError {
        push_log(
            &self.log,
            format!("engine {path} answered {status}: {}", snippet(body)),
        );
        AppError::Engine(status_message(status, body).into())
    }

    /// Sends the chat request and waits up to `header_wait` for the answer's
    /// headers. b12329 may send them only with its first progress event, so
    /// this wait is a prompt-phase silence, sized by `StallWatch`.
    async fn start_stream(&self, body: Value, header_wait: Duration) -> Result<LocalBody> {
        self.ready().await?;
        let send = self
            .client
            .post(self.url("/v1/chat/completions"))
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send();
        let resp = match tokio::time::timeout(header_wait, send).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => return Err(AppError::Engine(MSG_NOT_RESPONDING.into())),
            Err(_) => {
                push_log(&self.log, "engine sent no response headers in time");
                self.report_hang();
                return Err(AppError::Engine(MSG_INTERRUPTED.into()));
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let text = tokio::time::timeout(SHORT_TIMEOUT, resp.text())
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            return Err(self.status_error("/v1/chat/completions", status.as_u16(), &text));
        }
        Ok(LocalBody(
            resp.bytes_stream()
                .map(|r| r.map(|b| b.to_vec()).map_err(|_| ()))
                .boxed(),
        ))
    }

    /// Raw meaning vectors for `inputs`, ordered as the inputs were. POSTs
    /// `/v1/embeddings`; a count mismatch or unreadable body is `MSG_UNREADABLE`
    /// with a line in the diagnostics log.
    pub async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        self.ready().await?;
        let body = serde_json::json!({ "input": inputs });
        let resp = self
            .client
            .post(self.url("/v1/embeddings"))
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(|_| AppError::Engine(MSG_NOT_RESPONDING.into()))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|_| AppError::Engine(MSG_NOT_RESPONDING.into()))?;
        if !status.is_success() {
            return Err(self.status_error("/v1/embeddings", status.as_u16(), &text));
        }
        let value: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                push_log(
                    &self.log,
                    format!(
                        "engine /v1/embeddings sent unreadable JSON ({e}): {}",
                        snippet(&text)
                    ),
                );
                return Err(AppError::Engine(MSG_UNREADABLE.into()));
            }
        };
        match parse_embeddings(&value, inputs.len()) {
            Ok(v) => Ok(v),
            Err(e) => {
                push_log(
                    &self.log,
                    format!(
                        "engine /v1/embeddings sent an unreadable answer: {}",
                        snippet(&text)
                    ),
                );
                Err(e)
            }
        }
    }
}

/// The sidecar's reply body, read with a silence limit per read.
struct LocalBody(BoxStream<'static, std::result::Result<Vec<u8>, ()>>);

#[async_trait]
impl ChunkSource for LocalBody {
    async fn next(&mut self, limit: Duration) -> Chunk {
        match tokio::time::timeout(limit, self.0.next()).await {
            Ok(Some(Ok(b))) => Chunk::Data(b),
            Ok(Some(Err(()))) | Ok(None) => Chunk::End,
            Err(_) => Chunk::Idle,
        }
    }
}

#[async_trait]
impl Wire for LlamaEngine {
    async fn post_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.ready().await?;
        let resp = self
            .client
            .post(self.url(path))
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .timeout(SHORT_TIMEOUT)
            .send()
            .await
            .map_err(|_| AppError::Engine(MSG_NOT_RESPONDING.into()))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|_| AppError::Engine(MSG_NOT_RESPONDING.into()))?;
        if !status.is_success() {
            return Err(self.status_error(path, status.as_u16(), &text));
        }
        serde_json::from_str(&text).map_err(|e| {
            push_log(
                &self.log,
                format!(
                    "engine {path} sent unreadable JSON ({e}): {}",
                    snippet(&text)
                ),
            );
            AppError::Engine(MSG_UNREADABLE.into())
        })
    }

    fn diag(&self, line: String) {
        push_log(&self.log, line);
    }

    fn unreadable(&self) -> AppError {
        AppError::Engine(MSG_UNREADABLE.into())
    }

    fn interrupted(&self) -> &'static str {
        MSG_INTERRUPTED
    }

    fn reply_failed(&self) -> &'static str {
        MSG_REPLY_FAILED
    }

    fn report_hang(&self) {
        LlamaEngine::report_hang(self);
    }
}

/// Reads `data[*].embedding` from an embeddings answer, ordered by
/// `data[*].index`. Every index in `0..n` must be present exactly once; any
/// other shape is `MSG_UNREADABLE`.
fn parse_embeddings(v: &Value, n: usize) -> Result<Vec<Vec<f32>>> {
    let unreadable = || AppError::Engine(MSG_UNREADABLE.into());
    let data = v["data"].as_array().ok_or_else(unreadable)?;
    if data.len() != n {
        return Err(unreadable());
    }
    let mut out: Vec<Option<Vec<f32>>> = vec![None; n];
    for item in data {
        let index = usize::try_from(item["index"].as_u64().ok_or_else(unreadable)?)
            .map_err(|_| unreadable())?;
        if index >= n || out[index].is_some() {
            return Err(unreadable());
        }
        let numbers = item["embedding"].as_array().ok_or_else(unreadable)?;
        let mut vec = Vec::with_capacity(numbers.len());
        for x in numbers {
            vec.push(x.as_f64().ok_or_else(unreadable)? as f32);
        }
        out[index] = Some(vec);
    }
    out.into_iter().map(|o| o.ok_or_else(unreadable)).collect()
}

/// A plain message for an error status from the server. The raw body is
/// only used to recognise a context overflow.
fn status_message(status: u16, body: &str) -> &'static str {
    if wire::is_context_overflow(status, body) {
        return wire::MSG_TOO_LONG;
    }
    match status {
        401 | 403 => "The model refused the request. Restart the app.",
        503 => "The model is still loading. Try again in a moment.",
        _ => "The model could not answer. Try again.",
    }
}

#[async_trait]
impl Engine for LlamaEngine {
    fn context_size(&self) -> u32 {
        self.context_size
    }

    fn sees_pictures(&self) -> bool {
        self.vision
    }

    async fn uses_tools(&self) -> bool {
        if self.ready().await.is_err() {
            return false;
        }
        if let Some(&on) = self.tools.get() {
            return on;
        }
        match self.read_tool_support().await {
            Some(on) => {
                let _ = self.tools.set(on);
                on
            }
            None => false,
        }
    }

    async fn count_tokens(&self, text: &str) -> Result<u32> {
        wire::count_tokens(self, text).await
    }

    async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32> {
        if self.vision {
            wire::count_chat_tokens(self, msgs).await
        } else {
            let mapped: Vec<ChatMessage> = msgs.iter().map(ChatMessage::pictures_as_text).collect();
            wire::count_chat_tokens(self, &mapped).await
        }
    }

    async fn stream(
        &self,
        req: ChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let req = if self.vision {
            req
        } else {
            let messages = req
                .messages
                .iter()
                .map(ChatMessage::pictures_as_text)
                .collect();
            ChatRequest { messages, ..req }
        };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Role;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn chunk(content: &str) -> String {
        format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"finish_reason":null,"delta":{"content":content}}]})
        )
    }

    fn req() -> ChatRequest {
        ChatRequest {
            messages: vec![ChatMessage::new(Role::User, "hi")],
            max_tokens: 5,
            temperature: 0.5,
            top_p: 0.9,
            top_k: None,
            min_p: None,
            repeat_penalty: None,
            thinking_budget: None,
            tools: None,
        }
    }

    /// A one-connection HTTP server on 127.0.0.1 that reads the request,
    /// writes `response` (possibly nothing), then holds the connection open.
    async fn mock(response: Vec<u8>) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 8192];
            let _ = s.read(&mut buf).await;
            let _ = s.write_all(&response).await;
            let _ = s.flush().await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        port
    }

    fn sse_head() -> String {
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
            .into()
    }

    fn http_chunk(s: &str) -> String {
        format!("{:x}\r\n{s}\r\n", s.len())
    }

    async fn collect(e: &LlamaEngine, cancel: CancellationToken) -> (Vec<StreamEvent>, Result<()>) {
        let (tx, mut rx) = mpsc::channel(64);
        let r = tokio::time::timeout(Duration::from_secs(20), e.stream(req(), tx, cancel))
            .await
            .expect("stream must not hang");
        let mut out = vec![];
        while let Some(ev) = rx.recv().await {
            out.push(ev);
        }
        (out, r)
    }

    #[test]
    fn status_messages_are_plain() {
        let raw = r#"{"error":{"message":"the request exceeds the available context size"}}"#;
        assert!(status_message(400, raw).contains("longer than the model can read"));
        assert!(!status_message(500, r#"{"error":{"message":"secret"}}"#).contains("secret"));
    }

    #[test]
    fn embeddings_follow_the_index_whatever_the_order() {
        let v = json!({
            "data": [
                {"index": 1, "embedding": [0.5, 0.25]},
                {"index": 0, "embedding": [1.0, 2.0]}
            ]
        });
        assert_eq!(
            parse_embeddings(&v, 2).unwrap(),
            vec![vec![1.0, 2.0], vec![0.5, 0.25]]
        );
    }

    #[test]
    fn a_count_mismatch_or_missing_index_is_unreadable() {
        let short = json!({"data": [{"index": 0, "embedding": [1.0]}]});
        assert!(matches!(
            parse_embeddings(&short, 2),
            Err(AppError::Engine(m)) if m == MSG_UNREADABLE
        ));
        let repeated = json!({
            "data": [
                {"index": 0, "embedding": [1.0]},
                {"index": 0, "embedding": [2.0]}
            ]
        });
        assert!(parse_embeddings(&repeated, 2).is_err());
        let no_data = json!({"error": "nope"});
        assert!(parse_embeddings(&no_data, 0).is_err());
    }

    #[test]
    fn engine_only_targets_localhost() {
        let e = LlamaEngine::new(51234, "k".into(), 4096);
        assert_eq!(e.url("/health"), "http://127.0.0.1:51234/health");
    }

    #[tokio::test]
    async fn dead_server_gives_error_event_not_hang() {
        // Bind then drop to get a port nothing listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let e = LlamaEngine::new(port, "k".into(), 4096);
        let (ev, r) = collect(&e, CancellationToken::new()).await;
        assert!(matches!(r, Err(AppError::Engine(_))));
        assert!(matches!(ev.as_slice(), [StreamEvent::Error(_)]));
    }

    #[tokio::test]
    async fn unavailable_engine_fails_fast() {
        let e = LlamaEngine::new(1, "k".into(), 4096);
        e.set_state(EngineState::Unavailable);
        assert!(matches!(
            e.count_tokens("hi").await,
            Err(AppError::EngineUnavailable(_))
        ));
    }

    #[tokio::test]
    async fn stalled_stream_times_out_with_interrupted() {
        let port = mock((sse_head() + &http_chunk(&chunk("partial"))).into_bytes()).await;
        let e =
            LlamaEngine::new(port, "k".into(), 4096).with_idle_timeout(Duration::from_millis(300));
        let (ev, r) = collect(&e, CancellationToken::new()).await;
        assert_eq!(
            ev,
            vec![
                StreamEvent::Token("partial".into()),
                StreamEvent::Error(MSG_INTERRUPTED.into())
            ]
        );
        assert!(matches!(r, Err(AppError::Engine(_))));
        // The supervisor is told the server is stuck, once.
        assert!(e.take_hang());
        assert!(!e.take_hang());
    }

    /// A single-slot server: it serves one connection at a time, each a
    /// reply of `tokens` tokens 100 ms apart, then the next connection.
    async fn one_slot_server(tokens: usize) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                let mut buf = [0u8; 8192];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(sse_head().as_bytes()).await;
                for i in 0..tokens {
                    let _ = s
                        .write_all(http_chunk(&chunk(&format!("t{i}"))).as_bytes())
                        .await;
                    let _ = s.flush().await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                let done = format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"finish_reason":"stop","delta":{}}]})
                );
                let _ = s.write_all(http_chunk(&done).as_bytes()).await;
                let _ = s.write_all(b"0\r\n\r\n").await;
                let _ = s.flush().await;
            }
        });
        port
    }

    /// A title request sent while a reply is being written waits its turn;
    /// the wait never counts as silence (the idle limit here is 300 ms and
    /// the reply in front takes about a second).
    #[tokio::test]
    async fn a_queued_request_waits_without_timing_out() {
        let port = one_slot_server(10).await;
        let e = Arc::new(
            LlamaEngine::new(port, "k".into(), 4096).with_idle_timeout(Duration::from_millis(300)),
        );
        let first = {
            let e = e.clone();
            tokio::spawn(async move { collect(&e, CancellationToken::new()).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (second, r2) = collect(&e, CancellationToken::new()).await;
        let (first, r1) = first.await.unwrap();
        assert!(r1.is_ok(), "{first:?}");
        assert!(r2.is_ok(), "{second:?}");
        assert!(matches!(second.last(), Some(StreamEvent::Done { .. })));
        assert!(!e.take_hang());
    }

    #[tokio::test]
    async fn a_queued_request_can_be_cancelled_while_it_waits() {
        let port = one_slot_server(30).await;
        let e = Arc::new(LlamaEngine::new(port, "k".into(), 4096));
        let first = {
            let e = e.clone();
            let c = CancellationToken::new();
            let c2 = c.clone();
            (tokio::spawn(async move { collect(&e, c).await }), c2)
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (_, r) = collect(&e, cancel).await;
        assert!(matches!(r, Err(AppError::Cancelled)));
        first.1.cancel();
        let _ = first.0.await;
    }

    // ---- Slow prompts versus hung servers (paused time) ----
    //
    // These run on tokio's paused clock, so a 90 s gap costs a fraction of a
    // second, while the fake still speaks real HTTP over a loopback socket.
    // Tokio's own auto-advance is not used: it can jump to the next timer
    // while bytes are still in flight on the socket (seen on Windows), which
    // fires timeouts the real server would never hit. `on_virtual_clock`
    // moves the clock itself in small steps instead.

    /// Virtual time moved per step by `on_virtual_clock`.
    const STEP: Duration = Duration::from_millis(500);

    /// Runs `fut` with the clock paused, moving it forward `STEP` at a time
    /// and giving the sockets a real moment (3 ms) to deliver between steps.
    /// Delivery can still lag a step or two under load, which only makes a
    /// timeout fire later, so timing checks are exact below and loose above.
    async fn on_virtual_clock<F: std::future::Future>(fut: F) -> F::Output {
        // While a blocking task is in flight tokio never auto-advances.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let hold = tokio::task::spawn_blocking(move || {
            let _ = held.recv();
        });
        tokio::pin!(fut);
        let out = loop {
            tokio::select! {
                biased;
                out = &mut fut => break out,
                _ = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_micros(3000))) => {
                    tokio::time::advance(STEP).await;
                }
            }
        };
        drop(release);
        let _ = hold.await;
        out
    }

    /// A one-connection server that reads the request, then plays `steps`:
    /// wait the given time, write the bytes. Then it holds the connection
    /// open, silent, for an hour.
    async fn scripted(steps: Vec<(Duration, String)>) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 65536];
            let _ = s.read(&mut buf).await;
            for (wait, bytes) in steps {
                tokio::time::sleep(wait).await;
                let _ = s.write_all(bytes.as_bytes()).await;
                let _ = s.flush().await;
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
        });
        port
    }

    fn progress(total: u64, cache: u64, processed: u64) -> String {
        format!(
            "data: {}\n\n",
            json!({"choices":[],"prompt_progress":{"total":total,"cache":cache,"processed":processed,"time_ms":1}})
        )
    }

    fn done_chunk() -> String {
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"finish_reason":"stop","delta":{}}]})
        )
    }

    /// A request whose prompt is about `chars` characters long.
    fn long_req(chars: usize) -> ChatRequest {
        ChatRequest {
            messages: vec![ChatMessage::new(Role::User, "a".repeat(chars))],
            ..req()
        }
    }

    /// Streams `r` on the paused clock; returns the events, the result and
    /// how much (virtual) time the stream took.
    async fn collect_paused(
        e: &LlamaEngine,
        r: ChatRequest,
    ) -> (Vec<StreamEvent>, Result<()>, Duration) {
        let (tx, mut rx) = mpsc::channel(64);
        let t0 = tokio::time::Instant::now();
        let res = on_virtual_clock(tokio::time::timeout(
            Duration::from_secs(3600),
            e.stream(r, tx, CancellationToken::new()),
        ))
        .await
        .expect("stream must end");
        let took = t0.elapsed();
        let mut out = vec![];
        while let Some(ev) = rx.recv().await {
            out.push(ev);
        }
        (out, res, took)
    }

    /// A long prompt on a slow processor: 90 s pass before the headers and
    /// the first progress event, then each batch is reported 90 s apart.
    /// None of that is a hang. Upstream sends each event before decoding its
    /// batch, but b12329 may hold back the headers until its first result;
    /// `StallWatch` sizes every wait for either ordering (see `engine::stall`),
    /// and this script plays the slower one.
    #[tokio::test(start_paused = true)]
    async fn slow_prompt_without_tokens_is_not_a_hang() {
        let gap = Duration::from_secs(90);
        let total = 1024;
        let port = scripted(vec![
            (gap, sse_head() + &http_chunk(&progress(total, 0, 256))),
            (gap, http_chunk(&progress(total, 0, 512))),
            (gap, http_chunk(&progress(total, 0, 768))),
            (gap, http_chunk(&progress(total, 0, 1024))),
            (gap, http_chunk(&chunk("Hel"))),
            (Duration::from_secs(1), http_chunk(&chunk("lo"))),
            (Duration::from_secs(1), http_chunk(&done_chunk())),
        ])
        .await;
        let e = LlamaEngine::new(port, "k".into(), 8192);
        let (ev, r, _) = collect_paused(&e, long_req(3000)).await;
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
        assert!(!e.take_hang(), "a slow prompt must not restart the server");
    }

    /// Once the reply is being written, 61 s of silence is a hang, exactly
    /// as before: the reply is interrupted and the supervisor is told.
    #[tokio::test(start_paused = true)]
    async fn silence_after_tokens_is_a_hang() {
        let port = scripted(vec![
            (
                Duration::from_secs(1),
                sse_head() + &http_chunk(&progress(1024, 0, 1024)),
            ),
            (Duration::from_secs(1), http_chunk(&chunk("partial"))),
        ])
        .await;
        let e = LlamaEngine::new(port, "k".into(), 8192);
        let (ev, r, took) = collect_paused(&e, long_req(3000)).await;
        assert_eq!(
            ev,
            vec![
                StreamEvent::Token("partial".into()),
                StreamEvent::Error(MSG_INTERRUPTED.into())
            ]
        );
        assert!(matches!(r, Err(AppError::Engine(_))));
        assert!(e.take_hang());
        assert!(!e.take_hang());
        // Caught by the 60 s idle limit, not a longer prompt-phase limit.
        let after_token = took - Duration::from_secs(2);
        assert!(
            after_token >= Duration::from_secs(60) && after_token < Duration::from_secs(65),
            "{took:?}"
        );
    }

    /// A server that accepts a short prompt and never answers is still
    /// caught: a little past the idle limit, well short of the 10-minute cap.
    /// "hi" is estimated at 48 tokens: 60 s + 48 x 0.5 s = 84 s.
    #[tokio::test(start_paused = true)]
    async fn silent_server_on_a_short_prompt_is_caught_quickly() {
        let port = scripted(vec![]).await;
        let e = LlamaEngine::new(port, "k".into(), 8192);
        let (ev, r, took) = collect_paused(&e, req()).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_INTERRUPTED.into())]);
        assert!(r.is_err());
        assert!(e.take_hang(), "a server that never answers is hung");
        assert!(
            took >= Duration::from_secs(84) && took < Duration::from_secs(89),
            "{took:?}"
        );
    }

    /// A very long prompt gets the full header wait, and no more: a server
    /// that never answers is caught at the 10-minute cap.
    #[tokio::test(start_paused = true)]
    async fn silent_server_on_a_long_prompt_is_caught_at_the_cap() {
        let port = scripted(vec![]).await;
        let e = LlamaEngine::new(port, "k".into(), 32768);
        let (ev, r, took) = collect_paused(&e, long_req(60_000)).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_INTERRUPTED.into())]);
        assert!(r.is_err());
        assert!(e.take_hang());
        assert!(
            took >= Duration::from_secs(600) && took < Duration::from_secs(605),
            "{took:?}"
        );
    }

    /// Prompt progress that stops mid-prompt (alive socket, no more
    /// batches) is a hang once one batch has had far longer than it needs.
    #[tokio::test(start_paused = true)]
    async fn progress_that_stops_mid_prompt_is_a_hang() {
        let port = scripted(vec![(
            Duration::from_secs(1),
            sse_head() + &http_chunk(&progress(4096, 0, 256)),
        )])
        .await;
        let e = LlamaEngine::new(port, "k".into(), 8192);
        let (ev, r, took) = collect_paused(&e, long_req(12_000)).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_INTERRUPTED.into())]);
        assert!(r.is_err());
        assert!(e.take_hang());
        // One 256-token batch is allowed 60 s + 256 x 0.5 s.
        let after = took - Duration::from_secs(1);
        assert!(
            after >= Duration::from_secs(188) && after < Duration::from_secs(193),
            "{took:?}"
        );
    }

    /// After progress says the prompt is fully processed, the wait for the
    /// first token covers the last batch only, then counts as a hang.
    #[tokio::test(start_paused = true)]
    async fn no_first_token_after_full_prompt_is_a_hang() {
        let port = scripted(vec![(
            Duration::from_secs(1),
            sse_head() + &http_chunk(&progress(300, 0, 256)) + &http_chunk(&progress(300, 0, 300)),
        )])
        .await;
        let e = LlamaEngine::new(port, "k".into(), 8192);
        let (ev, r, took) = collect_paused(&e, long_req(900)).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_INTERRUPTED.into())]);
        assert!(r.is_err());
        assert!(e.take_hang());
        // The last batch held 44 tokens: 60 s + 44 x 0.5 s = 82 s.
        let after = took - Duration::from_secs(1);
        assert!(
            after >= Duration::from_secs(82) && after < Duration::from_secs(87),
            "{took:?}"
        );
    }

    #[tokio::test]
    async fn no_response_times_out_with_interrupted() {
        let port = mock(vec![]).await;
        let e =
            LlamaEngine::new(port, "k".into(), 4096).with_idle_timeout(Duration::from_millis(300));
        let (ev, r) = collect(&e, CancellationToken::new()).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_INTERRUPTED.into())]);
        assert!(r.is_err());
    }

    #[tokio::test]
    async fn cancel_works_while_channel_is_full() {
        let mut body = sse_head();
        for i in 0..10 {
            body += &http_chunk(&chunk(&format!("t{i}")));
        }
        let port = mock(body.into_bytes()).await;
        let e = LlamaEngine::new(port, "k".into(), 4096);
        // Capacity 1 and nobody reading: the second token blocks in send.
        let (tx, _rx) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            c2.cancel();
        });
        let r = tokio::time::timeout(Duration::from_secs(5), e.stream(req(), tx, cancel))
            .await
            .expect("cancel must not wait on a full channel");
        assert!(matches!(r, Err(AppError::Cancelled)));
    }

    #[tokio::test]
    async fn error_chunk_is_logged_but_user_sees_plain_text() {
        let err = format!("data: {}\n\n", json!({"error":{"message":"raw boom 123"}}));
        let port = mock((sse_head() + &http_chunk(&err)).into_bytes()).await;
        let e = LlamaEngine::new(port, "k".into(), 4096);
        let (ev, _) = collect(&e, CancellationToken::new()).await;
        assert_eq!(ev, vec![StreamEvent::Error(MSG_REPLY_FAILED.into())]);
        assert!(e.recent_log().iter().any(|l| l.contains("raw boom 123")));
    }

    #[tokio::test]
    async fn error_status_is_logged_but_user_sees_plain_text() {
        let body = r#"{"error":{"message":"raw secret detail"}}"#;
        let resp = format!(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let port = mock(resp.into_bytes()).await;
        let e = LlamaEngine::new(port, "k".into(), 4096);
        let err = e.count_tokens("hi").await.unwrap_err();
        assert!(matches!(&err, AppError::Engine(m) if !m.contains("raw secret")));
        assert!(
            e.recent_log()
                .iter()
                .any(|l| l.contains("raw secret detail"))
        );
    }

    #[tokio::test]
    async fn unreadable_json_is_a_plain_error() {
        let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 8\r\n\r\nnot json";
        let port = mock(resp.as_bytes().to_vec()).await;
        let e = LlamaEngine::new(port, "k".into(), 4096);
        let err = e.count_tokens("hi").await.unwrap_err();
        assert!(matches!(&err, AppError::Engine(m) if m == MSG_UNREADABLE));
        assert!(e.recent_log().iter().any(|l| l.contains("not json")));
    }
}
