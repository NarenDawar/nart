//! Client for the local llama-server sidecar.
//!
//! This file holds the engine's own `reqwest::Client`, which is allowed
//! outside `net::NetDoor` (see `scripts/check-no-direct-http.ps1`) because it
//! can only reach `127.0.0.1`: the host is a constant, `new` asserts it, the
//! client ignores system proxies and follows no redirects.

use super::{ChatMessage, ChatRequest, Engine, MSG_INTERRUPTED, StreamEvent};
use crate::error::{AppError, Result};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

/// The only host the engine client may talk to.
pub const ENGINE_HOST: &str = "127.0.0.1";

/// How long a request waits for a starting or restarting engine.
const READY_WAIT: Duration = Duration::from_secs(120);
/// Per-request limit for the small tokenize / template calls.
const SHORT_TIMEOUT: Duration = Duration::from_secs(30);

const MSG_GAVE_UP: &str =
    "The model stopped working and could not be restarted. Try again, or restart the app.";
const MSG_NOT_RESPONDING: &str = "The model is not responding right now. Try again in a moment.";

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
    state: watch::Sender<EngineState>,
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
            state,
        }
    }

    pub fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> EngineState {
        *self.state.borrow()
    }

    /// Used by the supervisor when it restarts the server on a new port.
    pub(crate) fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::SeqCst);
    }

    pub(crate) fn set_state(&self, s: EngineState) {
        self.state.send_replace(s);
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
            return Err(AppError::Engine(server_error_message(
                status.as_u16(),
                &text,
            )));
        }
        Ok(serde_json::from_str(&text)?)
    }

    async fn start_stream(&self, req: &ChatRequest) -> Result<reqwest::Response> {
        self.ready().await?;
        let resp = self
            .client
            .post(self.url("/v1/chat/completions"))
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/json")
            .body(chat_body(req).to_string())
            .send()
            .await
            .map_err(|_| AppError::Engine(MSG_NOT_RESPONDING.into()))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(AppError::Engine(server_error_message(
                status.as_u16(),
                &text,
            )));
        }
        Ok(resp)
    }
}

/// Thinking is turned off for v1 (ruling R7): the default model can think,
/// and the template flag below disables it.
fn template_kwargs() -> Value {
    json!({ "enable_thinking": false })
}

fn messages_json(msgs: &[ChatMessage]) -> Value {
    serde_json::to_value(msgs).unwrap_or(Value::Array(vec![]))
}

pub(crate) fn chat_body(req: &ChatRequest) -> Value {
    json!({
        "messages": messages_json(&req.messages),
        "stream": true,
        "stream_options": { "include_usage": true },
        "max_tokens": req.max_tokens,
        "temperature": req.temperature,
        "top_p": req.top_p,
        "chat_template_kwargs": template_kwargs(),
    })
}

/// A plain message for an error status from the server.
fn server_error_message(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string));
    match (status, detail) {
        (400, Some(d)) if d.contains("context") => format!(
            "The conversation is longer than the model can read at once ({d}). Start a new page or remove some text."
        ),
        (_, Some(d)) => format!("The model could not answer: {d}"),
        (_, None) => format!("The model could not answer (error {status}). Try again."),
    }
}

#[async_trait]
impl Engine for LlamaEngine {
    fn context_size(&self) -> u32 {
        self.context_size
    }

    async fn count_tokens(&self, text: &str) -> Result<u32> {
        let v = self
            .post_json("/tokenize", &json!({ "content": text }))
            .await?;
        let n = v["tokens"]
            .as_array()
            .ok_or_else(|| AppError::Data("tokenize answer had no tokens".into()))?
            .len();
        Ok(n as u32)
    }

    async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32> {
        let v = self
            .post_json(
                "/apply-template",
                &json!({ "messages": messages_json(msgs), "chat_template_kwargs": template_kwargs() }),
            )
            .await?;
        let prompt = v["prompt"]
            .as_str()
            .ok_or_else(|| AppError::Data("apply-template answer had no prompt".into()))?;
        self.count_tokens(prompt).await
    }

    async fn stream(
        &self,
        req: ChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let started = tokio::select! {
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            r = self.start_stream(&req) => r,
        };
        let resp = match started {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(StreamEvent::Error(e.to_string())).await;
                return Err(e);
            }
        };
        let mut body = resp.bytes_stream();
        let mut parser = SseParser::default();
        let mut reply = ReplyState::default();
        loop {
            let chunk = tokio::select! {
                // Dropping `body` here closes the connection, which stops generation.
                _ = cancel.cancelled() => return Err(AppError::Cancelled),
                c = body.next() => c,
            };
            let outcome = match chunk {
                Some(Ok(bytes)) => {
                    let mut out = Step::Continue;
                    for data in parser.feed(&bytes) {
                        for ev in reply.handle(&data) {
                            let terminal = !matches!(ev, StreamEvent::Token(_));
                            let is_err = matches!(ev, StreamEvent::Error(_));
                            if tx.send(ev.clone()).await.is_err() {
                                return Err(AppError::Cancelled);
                            }
                            if terminal {
                                out = if is_err {
                                    Step::Failed(ev)
                                } else {
                                    Step::Finished
                                };
                                break;
                            }
                        }
                        if !matches!(out, Step::Continue) {
                            break;
                        }
                    }
                    out
                }
                // Connection dropped or the server exited mid-reply.
                Some(Err(_)) | None => {
                    let ev = reply.finish_truncated();
                    let _ = tx.send(ev.clone()).await;
                    Step::Failed(ev)
                }
            };
            match outcome {
                Step::Continue => continue,
                Step::Finished => return Ok(()),
                Step::Failed(StreamEvent::Error(m)) => return Err(AppError::Engine(m)),
                Step::Failed(_) => return Err(AppError::Engine(MSG_INTERRUPTED.into())),
            }
        }
    }
}

enum Step {
    Continue,
    Finished,
    Failed(StreamEvent),
}

/// Splits a server-sent-events byte stream into the payloads of `data:` lines.
/// Bytes may arrive split anywhere, including inside a UTF-8 character.
#[derive(Default)]
pub(crate) struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = vec![];
        while let Some(nl) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Some(data) = line.strip_prefix("data:") {
                out.push(data.trim_start().to_string());
            }
        }
        out
    }
}

/// Turns `data:` payloads into `StreamEvent`s and remembers what it saw.
#[derive(Default)]
pub(crate) struct ReplyState {
    tokens_seen: u32,
    usage: Option<u32>,
    finish_seen: bool,
}

impl ReplyState {
    pub(crate) fn handle(&mut self, data: &str) -> Vec<StreamEvent> {
        if data == "[DONE]" {
            return vec![StreamEvent::Done {
                completion_tokens: self.usage.unwrap_or(self.tokens_seen),
            }];
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return vec![];
        };
        if let Some(msg) = v["error"]["message"].as_str() {
            return vec![StreamEvent::Error(format!(
                "The model could not answer: {msg}"
            ))];
        }
        if let Some(n) = v["usage"]["completion_tokens"].as_u64() {
            self.usage = Some(n as u32);
        } else if let Some(n) = v["timings"]["predicted_n"].as_u64() {
            self.usage.get_or_insert(n as u32);
        }
        let mut out = vec![];
        if let Some(choice) = v["choices"].get(0) {
            // Only `content` is reply text; `reasoning_content` (thinking) is ignored.
            if let Some(text) = choice["delta"]["content"].as_str()
                && !text.is_empty()
            {
                self.tokens_seen += 1;
                out.push(StreamEvent::Token(text.to_string()));
            }
            if choice["finish_reason"].is_string() {
                self.finish_seen = true;
            }
        }
        out
    }

    /// The stream ended without `[DONE]`. If the server had already said the
    /// reply was finished the reply is complete; otherwise it was cut off.
    pub(crate) fn finish_truncated(&self) -> StreamEvent {
        if self.finish_seen {
            StreamEvent::Done {
                completion_tokens: self.usage.unwrap_or(self.tokens_seen),
            }
        } else {
            StreamEvent::Error(MSG_INTERRUPTED.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Role;

    fn chunk(content: &str) -> String {
        format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"finish_reason":null,"delta":{"content":content}}]})
        )
    }

    fn run(parts: &[&[u8]]) -> Vec<StreamEvent> {
        let mut p = SseParser::default();
        let mut r = ReplyState::default();
        let mut out = vec![];
        for part in parts {
            for d in p.feed(part) {
                out.extend(r.handle(&d));
            }
        }
        if !out.iter().any(|e| !matches!(e, StreamEvent::Token(_))) {
            out.push(r.finish_truncated());
        }
        out
    }

    #[test]
    fn parses_tokens_and_done_with_usage() {
        let s = format!(
            "{}{}data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            chunk("Hel"),
            chunk("lo"),
            json!({"choices":[{"index":0,"finish_reason":"stop","delta":{}}]}),
            json!({"choices":[],"usage":{"completion_tokens":7,"prompt_tokens":3}}),
        );
        assert_eq!(
            run(&[s.as_bytes()]),
            vec![
                StreamEvent::Token("Hel".into()),
                StreamEvent::Token("lo".into()),
                StreamEvent::Done {
                    completion_tokens: 7
                },
            ]
        );
    }

    #[test]
    fn handles_bytes_split_mid_line_and_mid_char_and_crlf() {
        let s = chunk("héllo").replace('\n', "\r\n") + "data: [DONE]\r\n\r\n";
        let b = s.as_bytes();
        let cut = s.find('é').unwrap() + 1; // inside the two-byte é
        let ev = run(&[&b[..5], &b[5..cut], &b[cut..]]);
        assert_eq!(ev[0], StreamEvent::Token("héllo".into()));
        assert!(matches!(ev[1], StreamEvent::Done { .. }));
    }

    #[test]
    fn truncated_stream_ends_with_error() {
        let s = chunk("partial") + "data: {\"choices\":[{\"delta\":{\"cont";
        let ev = run(&[s.as_bytes()]);
        assert_eq!(ev[0], StreamEvent::Token("partial".into()));
        assert_eq!(ev[1], StreamEvent::Error(MSG_INTERRUPTED.into()));
    }

    #[test]
    fn stream_closed_after_finish_reason_is_done() {
        let s = chunk("hi")
            + &format!(
                "data: {}\n\n",
                json!({"choices":[{"finish_reason":"stop","delta":{}}],"timings":{"predicted_n":4}})
            );
        let ev = run(&[s.as_bytes()]);
        assert_eq!(
            ev[1],
            StreamEvent::Done {
                completion_tokens: 4
            }
        );
    }

    #[test]
    fn reasoning_content_is_ignored() {
        let s = format!(
            "data: {}\n\n{}data: [DONE]\n\n",
            json!({"choices":[{"delta":{"reasoning_content":"thinking..."}}]}),
            chunk("answer")
        );
        let ev = run(&[s.as_bytes()]);
        assert_eq!(ev[0], StreamEvent::Token("answer".into()));
        assert_eq!(ev.len(), 2);
    }

    #[test]
    fn error_chunk_becomes_error_event() {
        let s = format!(
            "data: {}\n\n",
            json!({"error":{"message":"boom","code":500}})
        );
        let ev = run(&[s.as_bytes()]);
        assert_eq!(
            ev,
            vec![StreamEvent::Error(
                "The model could not answer: boom".into()
            )]
        );
    }

    #[test]
    fn chat_body_disables_thinking_and_streams() {
        let b = chat_body(&ChatRequest {
            messages: vec![ChatMessage::new(Role::User, "hi")],
            max_tokens: 5,
            temperature: 0.5,
            top_p: 0.9,
        });
        assert_eq!(b["stream"], true);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(b["messages"][0]["role"], "user");
        assert_eq!(b["messages"][0]["content"], "hi");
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
        let (tx, mut rx) = mpsc::channel(8);
        let req = ChatRequest {
            messages: vec![ChatMessage::new(Role::User, "hi")],
            max_tokens: 5,
            temperature: 0.5,
            top_p: 0.9,
        };
        let r = tokio::time::timeout(
            Duration::from_secs(20),
            e.stream(req, tx, CancellationToken::new()),
        )
        .await
        .expect("stream must not hang");
        assert!(matches!(r, Err(AppError::Engine(_))));
        assert!(matches!(rx.recv().await, Some(StreamEvent::Error(_))));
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
}
