//! What every llama-server client shares, wherever the server runs: the
//! request bodies, reading the server-sent-events reply, counting tokens and
//! the stream loop with its hang rule.
//!
//! `llama` (the sidecar on 127.0.0.1) and `remote` (a llama-server on
//! another computer, reached through `net::NetDoor`) differ only in how
//! bytes travel, so each supplies a `Wire` (small JSON calls, diagnostics,
//! its plain messages) and a `ChunkSource` (the reply body). Nothing here
//! touches HTTP itself.

use super::stall::{StallPolicy, StallWatch, estimate_prompt_tokens};
use super::{ChatMessage, ChatRequest, MSG_INTERRUPTED, Role, StreamEvent, ToolCall};
use crate::error::{AppError, Result};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

/// Shown when a request no longer fits the model's context.
pub(crate) const MSG_TOO_LONG: &str =
    "This page is longer than the model can read at once. Start a new page or remove some text.";

/// Longest piece of raw server text copied into one diagnostics line.
const LOG_SNIPPET: usize = 500;

pub(crate) fn snippet(s: &str) -> String {
    s.chars().take(LOG_SNIPPET).collect()
}

// ------------------------------------------------------------ request bodies

/// Thinking is turned off for v1 (ruling R7): the default model can think,
/// and the template flag below disables it.
fn template_kwargs() -> Value {
    json!({ "enable_thinking": false })
}

/// The OpenAI-style message list. A message without pictures is a plain
/// `content` string, exactly as before pictures existed. A message with
/// pictures is a parts array: each picture as a JPEG data URL, in attach
/// order, then the text.
fn messages_json(msgs: &[ChatMessage]) -> Value {
    Value::Array(
        msgs.iter()
            .map(|m| {
                if let Some(id) = &m.tool_call_id {
                    return json!({ "role": "tool", "tool_call_id": id, "content": m.content });
                }
                if !m.tool_calls.is_empty() {
                    let calls: Vec<Value> = m
                        .tool_calls
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "type": "function",
                                "function": { "name": c.name, "arguments": c.arguments }
                            })
                        })
                        .collect();
                    let content = if m.content.is_empty() {
                        Value::Null
                    } else {
                        json!(m.content)
                    };
                    return json!({ "role": "assistant", "content": content, "tool_calls": calls });
                }
                let role = serde_json::to_value(m.role).unwrap_or(Value::Null);
                if m.images.is_empty() {
                    return json!({ "role": role, "content": m.content });
                }
                let mut parts: Vec<Value> = m
                    .images
                    .iter()
                    .map(|p| {
                        json!({
                            "type": "image_url",
                            "image_url": {
                                "url": format!("data:image/jpeg;base64,{}", p.jpeg_base64)
                            }
                        })
                    })
                    .collect();
                parts.push(json!({ "type": "text", "text": m.content }));
                json!({ "role": role, "content": parts })
            })
            .collect(),
    )
}

pub(crate) fn chat_body(req: &ChatRequest) -> Value {
    let mut body = json!({
        "messages": messages_json(&req.messages),
        "stream": true,
        "stream_options": { "include_usage": true },
        // One progress event per prompt batch: `StallWatch` uses them to tell
        // a slow prompt from a stuck server.
        "return_progress": true,
        "max_tokens": req.max_tokens,
        "temperature": req.temperature,
        "top_p": req.top_p,
        "chat_template_kwargs": template_kwargs(),
    });
    // Omitted when unset, so the server default applies.
    if let Some(v) = req.top_k {
        body["top_k"] = json!(v);
    }
    if let Some(v) = req.min_p {
        body["min_p"] = json!(v);
    }
    if let Some(v) = req.repeat_penalty {
        body["repeat_penalty"] = json!(v);
    }
    if let Some(budget) = req.thinking_budget {
        body["chat_template_kwargs"]["enable_thinking"] = json!(true);
        body["thinking_budget_tokens"] = json!(budget);
    }
    if let Some(tools) = &req.tools {
        body["tools"] = tools.clone();
    }
    body
}

/// Whether an error answer says the request is longer than the context.
/// The raw body is only read to recognise this case.
pub(crate) fn is_context_overflow(status: u16, body: &str) -> bool {
    status == 400
        && serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(str::to_lowercase))
            .is_some_and(|m| m.contains("context"))
}

// ------------------------------------------------------------ token counting

/// The small JSON calls and the plain wording of one llama-server client.
#[async_trait]
pub(crate) trait Wire: Send + Sync {
    /// POSTs `body` to `path` (for example `/tokenize`) and returns the
    /// answer's JSON. Errors are already plain.
    async fn post_json(&self, path: &str, body: &Value) -> Result<Value>;
    /// Adds a line to this client's diagnostics log (never shown as copy).
    fn diag(&self, line: String);
    /// The error for an answer this app could not read.
    fn unreadable(&self) -> AppError;
    /// The message for a reply cut off part way (connection dropped, server
    /// gone, or silent past the limit).
    fn interrupted(&self) -> &'static str;
    /// The message for a reply the server itself reported as failed.
    fn reply_failed(&self) -> &'static str;
    /// The server went silent while it was the one working on this reply.
    fn report_hang(&self);
}

/// Tokens in `text`, by the server's own tokenizer (`POST /tokenize`).
pub(crate) async fn count_tokens<W: Wire + ?Sized>(w: &W, text: &str) -> Result<u32> {
    let v = w
        .post_json("/tokenize", &json!({ "content": text }))
        .await?;
    let Some(tokens) = v["tokens"].as_array() else {
        w.diag("engine /tokenize answer had no tokens".into());
        return Err(w.unreadable());
    };
    Ok(u32::try_from(tokens.len()).unwrap_or(u32::MAX))
}

/// Tokens the messages take once the chat template is applied
/// (`POST /apply-template`, then `POST /tokenize` on the prompt).
/// What `/apply-template` is given for `msgs`: `None` for no messages (they
/// take no room). Chat templates such as Qwen3.5's raise an error when no
/// user turn is present, which is the case when a new page is measured with
/// only its system prompt, so an empty user turn is added then. That counts
/// a few wrapper tokens too many, never too few.
fn template_messages(msgs: &[ChatMessage]) -> Option<Value> {
    if msgs.is_empty() {
        return None;
    }
    // Pictures are counted from their stored estimate (`count_chat_tokens`),
    // so the template is applied to the text alone.
    let msgs: Vec<ChatMessage> = msgs.iter().map(ChatMessage::text_only).collect();
    if msgs.iter().any(|m| m.role == Role::User) {
        return Some(messages_json(&msgs));
    }
    let mut with_user = msgs;
    with_user.push(ChatMessage::new(Role::User, ""));
    Some(messages_json(&with_user))
}

pub(crate) async fn count_chat_tokens<W: Wire + ?Sized>(
    w: &W,
    msgs: &[ChatMessage],
) -> Result<u32> {
    let Some(messages) = template_messages(msgs) else {
        return Ok(0);
    };
    let v = w
        .post_json(
            "/apply-template",
            &json!({ "messages": messages, "chat_template_kwargs": template_kwargs() }),
        )
        .await?;
    let Some(prompt) = v["prompt"].as_str() else {
        w.diag("engine /apply-template answer had no prompt".into());
        return Err(w.unreadable());
    };
    let pictures = msgs
        .iter()
        .fold(0u32, |sum, m| sum.saturating_add(m.image_tokens()));
    Ok(count_tokens(w, prompt).await?.saturating_add(pictures))
}

// ------------------------------------------------------------ streaming

/// One read from a reply body.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Chunk {
    Data(Vec<u8>),
    /// The body ended, or the connection dropped.
    End,
    /// Nothing arrived within the limit.
    Idle,
}

/// A reply body that can be read with a silence limit per read.
#[async_trait]
pub(crate) trait ChunkSource: Send {
    async fn next(&mut self, limit: Duration) -> Chunk;
}

/// `tx.send` that gives up as soon as `cancel` fires (a full channel must not
/// make cancellation wait). `Err` means cancelled or the receiver is gone.
async fn send(
    tx: &mpsc::Sender<StreamEvent>,
    ev: StreamEvent,
    cancel: &CancellationToken,
) -> std::result::Result<(), ()> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(()),
        r = tx.send(ev) => r.map_err(|_| ()),
    }
}

/// Sends the closing `Error` (unless cancelled) and returns `Err(e)`.
async fn fail(
    tx: &mpsc::Sender<StreamEvent>,
    cancel: &CancellationToken,
    e: AppError,
) -> Result<()> {
    if send(tx, StreamEvent::Error(e.to_string()), cancel)
        .await
        .is_err()
        && cancel.is_cancelled()
    {
        return Err(AppError::Cancelled);
    }
    Err(e)
}

/// Streams one reply, following the contract of `Engine::stream`.
///
/// - Waits for `generation` first: a request queued behind another never
///   counts its wait as silence.
/// - `start` sends the chat body and waits at most the given time for the
///   answer to begin (a prompt-phase silence); its error is already plain.
/// - Silence is judged by `StallWatch` under `policy`: before the first
///   token by how much prompt work the server has in hand, after it by the
///   plain idle limit (Task 3's rule). Only the second kind, or a prompt that
///   stops reporting progress, counts as a hang (`Wire::report_hang`).
pub(crate) async fn stream_reply<W, S, F, Fut>(
    w: &W,
    generation: &Semaphore,
    policy: StallPolicy,
    req: ChatRequest,
    tx: mpsc::Sender<StreamEvent>,
    cancel: CancellationToken,
    start: F,
) -> Result<()>
where
    W: Wire + ?Sized,
    S: ChunkSource,
    F: FnOnce(Value, Duration) -> Fut,
    Fut: Future<Output = Result<S>>,
{
    let _turn = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        p = generation.acquire() => p.expect("the generation semaphore is never closed"),
    };
    let mut watch = StallWatch::new(policy, estimate_prompt_tokens(&req.messages));
    let started = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(AppError::Cancelled),
        r = start(chat_body(&req), watch.limit()) => r,
    };
    let mut body = match started {
        Ok(b) => b,
        Err(e) => return fail(&tx, &cancel, e).await,
    };
    let mut parser = SseParser::default();
    let mut reply = ReplyState::default();
    loop {
        // Dropping `body` on return closes the connection, which stops generation.
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            c = body.next(watch.limit()) => c,
        };
        let bytes = match next {
            Chunk::Data(b) => b,
            // Connection dropped or the server exited mid-reply.
            Chunk::End => {
                let events = reply.finish_truncated();
                if events.iter().any(|ev| matches!(ev, StreamEvent::Error(_))) {
                    w.diag("engine reply stream ended early".into());
                    return fail(&tx, &cancel, AppError::Engine(w.interrupted().into())).await;
                }
                for ev in events {
                    if send(&tx, ev, &cancel).await.is_err() {
                        return Err(AppError::Cancelled);
                    }
                }
                return Ok(());
            }
            Chunk::Idle => {
                // Past the limit `watch` set: idle while writing, or far
                // longer than one prompt batch needs. Either way the server
                // is stuck, not slow.
                w.diag(
                    if watch.writing() {
                        "engine reply stream went silent; giving up"
                    } else {
                        "engine went silent while reading the prompt; giving up"
                    }
                    .into(),
                );
                w.report_hang();
                return fail(&tx, &cancel, AppError::Engine(w.interrupted().into())).await;
            }
        };
        let Ok(lines) = parser.feed(&bytes) else {
            w.diag("engine reply had a line too long to keep; giving up".into());
            return fail(&tx, &cancel, AppError::Engine(w.reply_failed().into())).await;
        };
        for data in lines {
            watch.observe(&data);
            for ev in reply.handle(&data) {
                match ev {
                    StreamEvent::Error(raw) => {
                        w.diag(format!("engine reply error: {}", snippet(&raw)));
                        return fail(&tx, &cancel, AppError::Engine(w.reply_failed().into())).await;
                    }
                    StreamEvent::Done { .. } => {
                        if send(&tx, ev, &cancel).await.is_err() {
                            return Err(AppError::Cancelled);
                        }
                        return Ok(());
                    }
                    StreamEvent::Token(_) | StreamEvent::Thinking(_) => {
                        if send(&tx, ev, &cancel).await.is_err() {
                            return Err(AppError::Cancelled);
                        }
                    }
                    StreamEvent::ToolCalls(_) => {
                        if send(&tx, ev, &cancel).await.is_err() {
                            return Err(AppError::Cancelled);
                        }
                    }
                }
            }
        }
    }
}

/// The longest single event-stream line kept while waiting for its end. A
/// token chunk is a few hundred bytes; a line past this is a broken or
/// hostile server, and the reply fails instead of filling memory.
pub(crate) const SSE_LINE_MAX: usize = 1024 * 1024;

/// A line went past `SSE_LINE_MAX` without ending.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LineTooLong;

/// Splits a server-sent-events byte stream into the payloads of `data:` lines.
/// Bytes may arrive split anywhere, including inside a UTF-8 character.
#[derive(Default)]
pub(crate) struct SseParser {
    buf: Vec<u8>,
    /// A line went past the cap; every later feed is refused.
    too_long: bool,
}

impl SseParser {
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> std::result::Result<Vec<String>, LineTooLong> {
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
        if self.too_long || self.buf.len() > SSE_LINE_MAX {
            // Keep refusing; the reply is over.
            self.too_long = true;
            self.buf = Vec::new();
            return Err(LineTooLong);
        }
        Ok(out)
    }
}

/// Turns `data:` payloads into `StreamEvent`s and remembers what it saw.
/// An `Error` it returns carries the server's raw text; `stream_reply` logs
/// that and shows the user a plain message instead.
#[derive(Default)]
pub(crate) struct ReplyState {
    tokens_seen: u32,
    usage: Option<u32>,
    finish_seen: bool,
    /// The last chunk said `finish_reason: "length"`.
    length_limited: bool,
    /// Tool-call pieces collected by their `index`.
    tool_calls: BTreeMap<usize, ToolCall>,
}

impl ReplyState {
    fn done_events(&mut self) -> Vec<StreamEvent> {
        let mut out = vec![];
        if !self.tool_calls.is_empty() {
            let calls = std::mem::take(&mut self.tool_calls).into_values().collect();
            out.push(StreamEvent::ToolCalls(calls));
        }
        out.push(StreamEvent::Done {
            completion_tokens: self.usage.unwrap_or(self.tokens_seen),
            length_limited: self.length_limited,
        });
        out
    }

    pub(crate) fn handle(&mut self, data: &str) -> Vec<StreamEvent> {
        if data == "[DONE]" {
            return self.done_events();
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return vec![];
        };
        if let Some(msg) = v["error"]["message"].as_str() {
            return vec![StreamEvent::Error(msg.to_string())];
        }
        if let Some(n) = v["usage"]["completion_tokens"].as_u64() {
            self.usage = Some(n as u32);
        } else if let Some(n) = v["timings"]["predicted_n"].as_u64() {
            self.usage.get_or_insert(n as u32);
        }
        let mut out = vec![];
        if let Some(choice) = v["choices"].get(0) {
            // `reasoning_content` is the model's thinking; `content` is the
            // reply text. Thinking goes out first and is not counted as reply
            // tokens.
            if let Some(text) = choice["delta"]["reasoning_content"].as_str()
                && !text.is_empty()
            {
                out.push(StreamEvent::Thinking(text.to_string()));
            }
            if let Some(text) = choice["delta"]["content"].as_str()
                && !text.is_empty()
            {
                self.tokens_seen += 1;
                out.push(StreamEvent::Token(text.to_string()));
            }
            if let Some(pieces) = choice["delta"]["tool_calls"].as_array() {
                for piece in pieces {
                    let index =
                        usize::try_from(piece["index"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
                    let call = self.tool_calls.entry(index).or_insert_with(|| ToolCall {
                        id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                    if let Some(id) = piece["id"].as_str() {
                        call.id.push_str(id);
                    }
                    if let Some(name) = piece["function"]["name"].as_str() {
                        call.name.push_str(name);
                    }
                    if let Some(args) = piece["function"]["arguments"].as_str() {
                        call.arguments.push_str(args);
                    }
                }
            }
            if let Some(reason) = choice["finish_reason"].as_str() {
                self.finish_seen = true;
                self.length_limited = reason == "length";
            }
        }
        out
    }

    /// The stream ended without `[DONE]`. If the server had already said the
    /// reply was finished the reply is complete; otherwise it was cut off.
    pub(crate) fn finish_truncated(&mut self) -> Vec<StreamEvent> {
        if self.finish_seen {
            self.done_events()
        } else {
            vec![StreamEvent::Error(MSG_INTERRUPTED.into())]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            for d in p.feed(part).unwrap() {
                out.extend(r.handle(&d));
            }
        }
        if !out.iter().any(|e| !matches!(e, StreamEvent::Token(_))) {
            out.extend(r.finish_truncated());
        }
        out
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
                    completion_tokens: 7,
                    length_limited: false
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
    fn an_endless_line_is_refused_not_buffered() {
        let mut p = SseParser::default();
        // Lines up to the cap are fine, even when they arrive in pieces.
        let ok = format!("data: {}\n", "a".repeat(SSE_LINE_MAX - 8));
        let (head, tail) = ok.as_bytes().split_at(SSE_LINE_MAX / 2);
        assert_eq!(p.feed(head), Ok(vec![]));
        assert_eq!(p.feed(tail).unwrap().len(), 1);
        // A line that never ends is refused once it passes the cap, and the
        // parser keeps refusing.
        let mut p = SseParser::default();
        let piece = vec![b'x'; 64 * 1024];
        let mut refused = false;
        for _ in 0..(SSE_LINE_MAX / piece.len() + 2) {
            if p.feed(&piece).is_err() {
                refused = true;
                break;
            }
        }
        assert!(refused, "an endless line must be refused");
        assert!(p.feed(b"\n").is_err());
        assert!(p.buf.len() <= SSE_LINE_MAX + piece.len());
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
                completion_tokens: 4,
                length_limited: false
            }
        );
    }

    #[test]
    fn finish_reason_length_marks_the_reply_as_length_limited() {
        let s = chunk("cut")
            + &format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"finish_reason":"length","delta":{}}],"usage":{"completion_tokens":9}})
            );
        let ev = run(&[s.as_bytes()]);
        assert_eq!(
            ev[1],
            StreamEvent::Done {
                completion_tokens: 9,
                length_limited: true
            }
        );
    }

    #[test]
    fn progress_chunks_are_ignored() {
        let s = format!(
            "data: {}\n\n{}data: [DONE]\n\n",
            json!({"choices":[],"prompt_progress":{"total":10,"processed":5}}),
            chunk("answer")
        );
        let ev = run(&[s.as_bytes()]);
        assert_eq!(ev[0], StreamEvent::Token("answer".into()));
        assert_eq!(ev.len(), 2);
    }

    #[test]
    fn chat_body_turns_thinking_on_with_a_budget() {
        let b = chat_body(&ChatRequest {
            thinking_budget: Some(300),
            ..req()
        });
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(b["thinking_budget_tokens"], 300);
        let off = chat_body(&req());
        assert_eq!(off["chat_template_kwargs"]["enable_thinking"], false);
        assert!(off.get("thinking_budget_tokens").is_none());
    }

    #[test]
    fn pictures_go_first_as_data_urls_and_plain_messages_stay_strings() {
        use crate::engine::ImagePart;
        let mut with_pic = ChatMessage::new(Role::User, "What is this?");
        with_pic.images = vec![
            ImagePart {
                name: "a.png".into(),
                jpeg_base64: "AAA".into(),
                tokens: 10,
            },
            ImagePart {
                name: "b.jpg".into(),
                jpeg_base64: "BBB".into(),
                tokens: 20,
            },
        ];
        let blind = with_pic.pictures_as_text();
        assert!(blind.images.is_empty());
        assert_eq!(
            blind.content,
            "[picture: a.png]\n[picture: b.jpg]\n\nWhat is this?"
        );
        let v = messages_json(&[ChatMessage::new(Role::System, "Be kind."), with_pic.clone()]);
        assert_eq!(v[0], json!({"role": "system", "content": "Be kind."}));
        assert_eq!(v[1]["role"], "user");
        let parts = v[1]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0]["type"], "image_url");
        assert_eq!(parts[0]["image_url"]["url"], "data:image/jpeg;base64,AAA");
        assert_eq!(parts[1]["image_url"]["url"], "data:image/jpeg;base64,BBB");
        assert_eq!(parts[2], json!({"type": "text", "text": "What is this?"}));
        assert_eq!(with_pic.image_tokens(), 30);
        // The template is applied to text only: pictures are counted from
        // their stored estimate.
        let t = template_messages(&[with_pic]).unwrap();
        assert_eq!(t[0]["content"], "What is this?");
    }

    #[test]
    fn reasoning_becomes_thinking_events_in_order() {
        let s = format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\n{}data: [DONE]\n\n",
            json!({"choices":[{"delta":{"reasoning_content":"Let me "}}]}),
            json!({"choices":[],"prompt_progress":{"total":10,"cache":0,"processed":10,"time_ms":1}}),
            json!({"choices":[{"delta":{"reasoning_content":"think."}}]}),
            chunk("Answer"),
        );
        let ev = run(&[s.as_bytes()]);
        assert_eq!(ev[0], StreamEvent::Thinking("Let me ".into()));
        assert_eq!(ev[1], StreamEvent::Thinking("think.".into()));
        assert_eq!(ev[2], StreamEvent::Token("Answer".into()));
    }

    #[test]
    fn chat_body_disables_thinking_and_streams() {
        let b = chat_body(&req());
        assert_eq!(b["stream"], true);
        assert_eq!(b["return_progress"], true);
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(b["messages"][0]["role"], "user");
        assert_eq!(b["messages"][0]["content"], "hi");
    }

    #[test]
    fn chat_body_sends_extra_sampling_only_when_set() {
        let b = chat_body(&req());
        assert!(b.get("top_k").is_none());
        assert!(b.get("min_p").is_none());
        assert!(b.get("repeat_penalty").is_none());
        let b = chat_body(&ChatRequest {
            top_k: Some(40),
            min_p: Some(0.05),
            repeat_penalty: Some(1.1),
            ..req()
        });
        assert_eq!(b["top_k"], 40);
        assert_eq!(b["min_p"].as_f64().map(|v| (v * 100.0).round()), Some(5.0));
        assert_eq!(
            b["repeat_penalty"].as_f64().map(|v| (v * 10.0).round()),
            Some(11.0)
        );
    }

    /// Qwen3.5's template raises "No user query found" (HTTP 500) for a
    /// system message alone, which is what a new page measures; strict
    /// templates also reject an empty list.
    #[test]
    fn template_input_always_holds_a_user_turn() {
        assert_eq!(template_messages(&[]), None);
        let sys = [ChatMessage::new(Role::System, "Be kind.")];
        let v = template_messages(&sys).unwrap();
        assert_eq!(v[0]["role"], "system");
        assert_eq!(v[1]["role"], "user");
        assert_eq!(v[1]["content"], "");
        // A real user turn is left alone.
        let both = [sys[0].clone(), ChatMessage::new(Role::User, "hi")];
        assert_eq!(template_messages(&both).unwrap(), messages_json(&both));
    }

    fn tool_chunk(pieces: Value) -> String {
        format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"finish_reason":null,"delta":{"tool_calls":pieces}}]})
        )
    }

    #[test]
    fn spike_tool_call_stream_parses_into_one_call_then_done() {
        let s = format!(
            "{}{}{}{}data: {}\n\ndata: [DONE]\n\n",
            tool_chunk(
                json!([{"index":0,"id":"abc","type":"function","function":{"name":"calculate","arguments":"{"}}])
            ),
            tool_chunk(json!([{"index":0,"function":{"arguments":"\"expression\":\""}}])),
            tool_chunk(json!([{"index":0,"function":{"arguments":"6*7"}}])),
            tool_chunk(json!([{"index":0,"function":{"arguments":"\"}"}}])),
            json!({"choices":[{"index":0,"finish_reason":"tool_calls","delta":{}}]}),
        );
        assert_eq!(
            run(&[s.as_bytes()]),
            vec![
                StreamEvent::ToolCalls(vec![ToolCall {
                    id: "abc".into(),
                    name: "calculate".into(),
                    arguments: "{\"expression\":\"6*7\"}".into(),
                }]),
                StreamEvent::Done {
                    completion_tokens: 0,
                    length_limited: false,
                },
            ]
        );
    }

    #[test]
    fn interleaved_tool_calls_come_out_in_index_order() {
        let s = format!(
            "{}{}{}{}data: {}\n\ndata: [DONE]\n\n",
            tool_chunk(json!([
                {"index":1,"id":"b","type":"function","function":{"name":"second","arguments":"{\"y\""}},
                {"index":0,"id":"a","type":"function","function":{"name":"first","arguments":"{\"x\""}},
            ])),
            tool_chunk(json!([{"index":1,"function":{"arguments":":2}"}}])),
            tool_chunk(json!([{"index":0,"function":{"arguments":":1}"}}])),
            tool_chunk(json!([])),
            json!({"choices":[{"index":0,"finish_reason":"tool_calls","delta":{}}]}),
        );
        assert_eq!(
            run(&[s.as_bytes()]),
            vec![
                StreamEvent::ToolCalls(vec![
                    ToolCall {
                        id: "a".into(),
                        name: "first".into(),
                        arguments: "{\"x\":1}".into(),
                    },
                    ToolCall {
                        id: "b".into(),
                        name: "second".into(),
                        arguments: "{\"y\":2}".into(),
                    },
                ]),
                StreamEvent::Done {
                    completion_tokens: 0,
                    length_limited: false,
                },
            ]
        );
    }

    #[test]
    fn tool_turns_go_on_the_wire_as_assistant_calls_and_tool_results() {
        let calls = vec![ToolCall {
            id: "abc".into(),
            name: "calculate".into(),
            arguments: "{\"expression\":\"6*7\"}".into(),
        }];
        let v = messages_json(&[
            ChatMessage::assistant_calls("", calls.clone()),
            ChatMessage::tool_result("abc", "42"),
        ]);
        assert_eq!(v[0]["role"], "assistant");
        assert!(v[0]["content"].is_null());
        assert_eq!(
            v[0]["tool_calls"],
            json!([{
                "id": "abc",
                "type": "function",
                "function": {"name": "calculate", "arguments": "{\"expression\":\"6*7\"}"}
            }])
        );
        assert_eq!(
            v[1],
            json!({"role": "tool", "tool_call_id": "abc", "content": "42"})
        );
    }

    #[test]
    fn chat_body_sends_tools_only_when_set() {
        let b = chat_body(&ChatRequest {
            tools: Some(json!([1])),
            ..req()
        });
        assert_eq!(b["tools"], json!([1]));
        let b = chat_body(&req());
        assert!(b.get("tools").is_none());
    }

    #[test]
    fn text_only_keeps_tool_calls_and_tool_call_id() {
        let calls = vec![ToolCall {
            id: "abc".into(),
            name: "calculate".into(),
            arguments: "{}".into(),
        }];
        let assistant = ChatMessage::assistant_calls("hi", calls.clone());
        let t = assistant.text_only();
        assert_eq!(t.tool_calls, calls);
        let result = ChatMessage::tool_result("abc", "42");
        let t = result.text_only();
        assert_eq!(t.tool_call_id.as_deref(), Some("abc"));
        assert_eq!(t.content, "42");
    }

    #[test]
    fn context_overflow_is_recognised_only_from_a_400() {
        let raw = r#"{"error":{"message":"the request exceeds the available context size"}}"#;
        assert!(is_context_overflow(400, raw));
        assert!(!is_context_overflow(500, raw));
        assert!(!is_context_overflow(400, r#"{"error":{"message":"bad"}}"#));
        assert!(!is_context_overflow(400, "not json"));
    }
}
