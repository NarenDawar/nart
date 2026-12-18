//! Honest memory: how full the model's context is, when to warn, and how to
//! condense old turns into a summary. Nothing is ever truncated silently.

use crate::chat::attachments::{self, Files};
use crate::chat::{prompt, tree};
use crate::engine::{ChatMessage, ChatRequest, Engine, StreamEvent};
use crate::error::{AppError, CondenseReason, Result};
use crate::store::Store;
use crate::store::conversations::{
    self, Condensation, ConversationId, MessageId, NewCondensation, Role,
};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub const WARN_AT: f32 = 0.80;
pub const CONDENSE_AT: f32 = 0.85;
pub const CONDENSE_TARGET: f32 = 0.50;
pub const KEEP_RECENT: usize = 4;
/// Room kept free for the reply; capped at a quarter of the context.
pub const RESERVED_FOR_REPLY: u32 = 1024;
const SUMMARY_MAX_TOKENS: u32 = 400;

pub const SUMMARY_PROMPT: &str = "Summarize the conversation below so it can replace the original messages.\nKeep names, numbers, decisions, the user's preferences and any open questions.\nIf it starts with an earlier summary, carry every fact from that summary into your notes as well; the earlier summary will be thrown away.\nWrite it as short plain notes. Do not add anything that wasn't said.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryUsage {
    pub used: u32,
    pub capacity: u32,
    pub reserved_for_reply: u32,
}

impl MemoryUsage {
    /// Share of the usable window (capacity minus the reply reserve) in use.
    pub fn fraction(&self) -> f32 {
        self.used as f32 / self.usable().max(1) as f32
    }

    /// Tokens the prompt may use: capacity minus the reply reserve.
    pub fn usable(&self) -> u32 {
        self.capacity.saturating_sub(self.reserved_for_reply)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MemoryState {
    Ok,
    Warn,
    NeedsCondense,
    TooBig { needed: u32, available: u32 },
}

/// Tokens held back for the reply in a context of `capacity` tokens:
/// `RESERVED_FOR_REPLY`, capped at a quarter of the capacity. A prompt may use
/// the rest, and a reply may never be longer than this (ruling R12).
pub fn reply_reserve(capacity: u32) -> u32 {
    RESERVED_FOR_REPLY.min(capacity / 4)
}

/// How much of the model's memory `msgs` take. The reply reserve is
/// `reply_reserve(capacity)`.
pub async fn measure(engine: &dyn Engine, msgs: &[ChatMessage]) -> Result<MemoryUsage> {
    let capacity = engine.context_size();
    Ok(MemoryUsage {
        used: engine.count_chat_tokens(msgs).await?,
        capacity,
        reserved_for_reply: reply_reserve(capacity),
    })
}

/// What to do before sending `next_input_tokens` more tokens on top of `usage`.
pub fn check(usage: &MemoryUsage, next_input_tokens: u32) -> MemoryState {
    let available = usage.usable().saturating_sub(usage.used);
    if next_input_tokens > available {
        // Only a message bigger than the whole window can never fit. Anything
        // smaller fits once older turns are condensed. `available` is then the
        // most a page can ever hold (ruling R18), not what is free right now.
        if next_input_tokens > usage.usable() {
            return MemoryState::TooBig {
                needed: next_input_tokens,
                available: usage.usable(),
            };
        }
        return MemoryState::NeedsCondense;
    }
    let after = MemoryUsage {
        used: usage.used.saturating_add(next_input_tokens),
        ..*usage
    };
    // the epsilon keeps exact boundaries (800 of 1000) on the right side of f32 rounding
    let f = after.fraction() + 1e-6;
    if f >= CONDENSE_AT {
        MemoryState::NeedsCondense
    } else if f >= WARN_AT {
        MemoryState::Warn
    } else {
        MemoryState::Ok
    }
}

/// The text the summary is written from: what was typed, plus attached files:
/// their text when `with_text`, otherwise only their names.
fn transcript(
    msgs: &[conversations::Message],
    earlier_summary: Option<&str>,
    files: &Files,
    with_text: bool,
) -> String {
    let mut out = String::new();
    if let Some(s) = earlier_summary.filter(|s| !s.trim().is_empty()) {
        out.push_str("Earlier summary:\n");
        out.push_str(s.trim());
        out.push_str("\n\n");
    }
    let lines: Vec<String> = msgs
        .iter()
        .filter(|m| prompt::is_sendable_with(m, files))
        .filter_map(|m| match m.role {
            Role::User => {
                let attached = files.get(&m.id).map(Vec::as_slice).unwrap_or_default();
                let note = if attached.is_empty() {
                    String::new()
                } else if with_text {
                    attached
                        .iter()
                        .map(|a| {
                            if a.picture.is_some() {
                                format!("\n[picture: {}]", a.filename)
                            } else {
                                format!(
                                    "\n{}",
                                    attachments::file_block(&a.filename, &a.extracted_text)
                                )
                            }
                        })
                        .collect::<String>()
                } else {
                    let names: Vec<&str> = attached.iter().map(|a| a.filename.as_str()).collect();
                    format!("\n(Attached files: {})", names.join(", "))
                };
                Some(format!("User: {}{}", m.content, note))
            }
            Role::Assistant => Some(format!("Assistant: {}", m.content)),
            Role::System => None,
        })
        .collect();
    out.push_str(&lines.join("\n"));
    out
}

fn summary_request(text: String) -> ChatRequest {
    ChatRequest {
        messages: vec![
            ChatMessage::new(Role::System, SUMMARY_PROMPT),
            ChatMessage::new(Role::User, text),
        ],
        max_tokens: SUMMARY_MAX_TOKENS,
        temperature: 0.2,
        top_p: 1.0,
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        thinking_budget: None,
        tools: None,
    }
}

/// Ask the engine for a summary; nothing is returned unless it finished cleanly.
async fn summarize(engine: &dyn Engine, req: ChatRequest) -> Result<String> {
    let (tx, mut rx) = mpsc::channel(64);
    let run = engine.stream(req, tx, CancellationToken::new());
    let collect = async {
        let mut text = String::new();
        let mut failure: Option<String> = None;
        let mut done = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::Token(t) => text.push_str(&t),
                StreamEvent::Done { .. } => done = true,
                StreamEvent::Error(m) => failure = Some(m),
                StreamEvent::Thinking(_) => {}
                StreamEvent::ToolCalls(_) => {}
            }
        }
        (text, failure, done)
    };
    let (res, (text, failure, done)) = tokio::join!(run, collect);
    if let Some(m) = failure {
        return Err(AppError::Engine(m));
    }
    res?;
    if !done || text.trim().is_empty() {
        return Err(AppError::Engine(
            "The model did not write a summary. Try condensing again.".into(),
        ));
    }
    Ok(text.trim().to_string())
}

/// Replace the oldest part of this branch with a summary (the originals stay
/// in the database). Keeps the last `KEEP_RECENT` messages verbatim, grows the
/// range oldest-first until the projected memory use is at most
/// `CONDENSE_TARGET`, and never asks for a summary that cannot fit the
/// context. Nothing is written until the summary is complete, and the write is
/// a single INSERT (one transaction).
///
/// - `KEEP_RECENT` counts sendable messages (see `prompt::is_sendable`), not rows.
/// - `pending_input_tokens` is the message about to be sent; the target is
///   (projected path usage + pending) <= `CONDENSE_TARGET` of the usable window.
/// - The range ends on an assistant message when possible, so the kept tail
///   starts with a user message.
/// - It does not loop: one summary per call. The caller re-measures once
///   afterwards and warns (never truncates) if it is still too full.
pub async fn condense(
    store: &Store,
    engine: &dyn Engine,
    conversation: ConversationId,
    leaf: MessageId,
    system_prompt: &str,
    pending_input_tokens: u32,
) -> Result<Condensation> {
    condense_detailed(
        store,
        engine,
        conversation,
        leaf,
        system_prompt,
        pending_input_tokens,
    )
    .await
    .map(|(c, _)| c)
}

/// `condense`, also saying whether file contents were left out.
///
/// Attached files go into the summary request when the request still fits the
/// context, so the summary can keep their facts. When it does not fit, only
/// their names are given and the second value is `true`: the caller must tell
/// the user that file contents were not kept.
pub async fn condense_detailed(
    store: &Store,
    engine: &dyn Engine,
    conversation: ConversationId,
    leaf: MessageId,
    system_prompt: &str,
    pending_input_tokens: u32,
) -> Result<(Condensation, bool)> {
    let path = tree::path_to(store, leaf)?;
    let files = attachments::files_for(store, &path)?;
    let conds = conversations::condensations_for(store, conversation)?;
    let prior = conds
        .iter()
        .filter_map(|c| {
            path.iter()
                .position(|m| m.id == c.last_message_id)
                .map(|pos| (pos, c))
        })
        .max_by_key(|(pos, c)| (*pos, c.id));
    let start = prior.map_or(0, |(pos, _)| pos + 1);
    let earlier = prior.map(|(_, c)| c.summary.as_str());
    // The kept tail starts at the KEEP_RECENT-th sendable message from the end.
    let end = path
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, m)| prompt::is_sendable_with(m, &files))
        .nth(KEEP_RECENT - 1)
        .map_or(0, |(i, _)| i);
    if end <= start {
        return Err(AppError::CannotCondense(CondenseReason::NotEnough));
    }
    // Largest k' <= k (at least 1) where the first kept message is a sendable
    // user message; unchanged when there is none.
    let round_down = |k: usize| {
        (1..=k)
            .rev()
            .find(|&k2| {
                let m = &path[start + k2];
                m.role == Role::User && prompt::is_sendable_with(m, &files)
            })
            .unwrap_or(k)
    };
    let kmax = round_down(end - start);
    let capacity = engine.context_size();

    // Largest range whose summary request fits the context (binary search:
    // the request only grows with the range).
    let fits = |k: usize, with_text: bool| {
        let req = summary_request(transcript(
            &path[start..start + k],
            earlier,
            &files,
            with_text,
        ));
        async move {
            let n = engine.count_chat_tokens(&req.messages).await?;
            Ok::<bool, AppError>(n.saturating_add(SUMMARY_MAX_TOKENS) <= capacity)
        }
    };
    // Names only is the floor: if even one message does not fit that way, stop.
    if !fits(1, false).await? {
        return Err(AppError::CannotCondense(CondenseReason::TooLong));
    }
    let largest = |with_text: bool| {
        let fits = &fits;
        async move {
            if !fits(1, with_text).await? {
                return Ok::<usize, AppError>(0);
            }
            let (mut lo, mut hi) = (1, kmax);
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                if fits(mid, with_text).await? {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            Ok(lo)
        }
    };
    let k_fit = largest(false).await?;
    let k_fit_text = largest(true).await?;

    // Smallest range whose projected use reaches the target (else the most we can take).
    let before = measure(
        engine,
        &prompt::assemble(&path, &conds, system_prompt, &files, None),
    )
    .await?;
    let reaches_target = |k: usize| {
        let mut with = conds.clone();
        with.push(Condensation {
            id: i64::MAX,
            conversation_id: conversation,
            first_message_id: path[start].id,
            last_message_id: path[start + k - 1].id,
            summary: String::new(),
            token_count: 0,
            created_at: 0,
        });
        let msgs = prompt::assemble(&path, &with, system_prompt, &files, None);
        async move {
            let after = engine.count_chat_tokens(&msgs).await?;
            let removed = before.used.saturating_sub(after);
            // the summary is expected to be much shorter than what it replaces
            let est = (removed / 3).min(SUMMARY_MAX_TOKENS);
            let projected = MemoryUsage {
                used: after + est + pending_input_tokens,
                ..before
            };
            Ok::<bool, AppError>(projected.fraction() <= CONDENSE_TARGET)
        }
    };
    let k_target = if reaches_target(kmax).await? {
        let (mut lo, mut hi) = (1, kmax);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if reaches_target(mid).await? {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    } else {
        kmax
    };
    let k = round_down(k_target.min(k_fit));

    let range = &path[start..start + k];
    if transcript(range, None, &files, false).trim().is_empty() {
        return Err(AppError::CannotCondense(CondenseReason::NotEnough));
    }
    // File text goes in when the whole request still fits; otherwise names only.
    let with_text = k <= k_fit_text;
    let files_trimmed = !with_text
        && range.iter().any(|m| {
            files
                .get(&m.id)
                .is_some_and(|fs| fs.iter().any(|a| a.picture.is_none()))
        });
    let summary = summarize(
        engine,
        summary_request(transcript(range, earlier, &files, with_text)),
    )
    .await?;
    let token_count = engine.count_tokens(&summary).await?;

    // The range's ends are anchors the export and the view point at, so they
    // are always real (sendable) messages, never a switch marker that happens
    // to sit at the boundary. Markers add nothing to the summary, and the
    // transcript above was non-empty, so both ends exist.
    let first = range
        .iter()
        .find(|m| prompt::is_sendable_with(m, &files))
        .ok_or(AppError::CannotCondense(CondenseReason::NotEnough))?;
    let last = range
        .iter()
        .rev()
        .find(|m| prompt::is_sendable_with(m, &files))
        .ok_or(AppError::CannotCondense(CondenseReason::NotEnough))?;

    // Only now, with a complete summary in hand, write it.
    let id = conversations::insert_condensation(
        store,
        NewCondensation {
            conversation_id: conversation,
            first_message_id: first.id,
            last_message_id: last.id,
            summary,
            token_count,
        },
    )?;
    let saved = conversations::condensations_for(store, conversation)?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or(AppError::NotFound)?;
    Ok((saved, files_trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{prompt, tree};
    use crate::engine::FakeEngine;
    use crate::store::conversations::{NewMessage, create_conversation, insert_message};
    use crate::store::testutil::fresh;

    fn usage(used: u32, capacity: u32, reserved: u32) -> MemoryUsage {
        MemoryUsage {
            used,
            capacity,
            reserved_for_reply: reserved,
        }
    }

    fn words(n: usize, tag: &str) -> String {
        (0..n)
            .map(|i| format!("{tag}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Alternating user/assistant messages of `w` words each; returns ids oldest first.
    fn chat(s: &Store, c: ConversationId, n: usize, w: usize) -> Vec<MessageId> {
        extend(s, c, &[], n, w)
    }

    fn extend(
        s: &Store,
        c: ConversationId,
        have: &[MessageId],
        n: usize,
        w: usize,
    ) -> Vec<MessageId> {
        let mut ids = have.to_vec();
        for _ in 0..n {
            let i = ids.len();
            let mut m = NewMessage::user(c, ids.last().copied(), &words(w, &format!("m{i}w")));
            if i % 2 == 1 {
                m.role = Role::Assistant;
            }
            ids.push(insert_message(s, m).unwrap());
        }
        ids
    }

    fn assembled(s: &Store, c: ConversationId, leaf: MessageId, sys: &str) -> Vec<ChatMessage> {
        let path = tree::path_to(s, leaf).unwrap();
        let conds = conversations::condensations_for(s, c).unwrap();
        prompt::assemble(&path, &conds, sys, &Files::new(), None)
    }

    fn user_text(r: &ChatRequest) -> String {
        r.messages[1].content.clone()
    }

    #[test]
    fn warn_from_80_percent() {
        assert_eq!(check(&usage(800, 2024, 1024), 0), MemoryState::Warn);
        assert_eq!(check(&usage(799, 2024, 1024), 0), MemoryState::Ok);
    }

    #[test]
    fn condense_from_85_percent() {
        assert_eq!(
            check(&usage(850, 2024, 1024), 0),
            MemoryState::NeedsCondense
        );
    }

    #[test]
    fn oversized_input_is_rejected() {
        assert_eq!(
            check(&usage(100, 2024, 1024), 5000),
            MemoryState::TooBig {
                needed: 5000,
                // The most the page can hold, not the 900 free right now.
                available: 1000
            }
        );
    }

    #[tokio::test]
    async fn measure_caps_reserved_at_a_quarter_of_capacity() {
        let e = FakeEngine::new(2000);
        let u = measure(&e, &[ChatMessage::new(Role::User, "a b c")])
            .await
            .unwrap();
        assert_eq!(u, usage(3, 2000, 500));
        let big = FakeEngine::new(8192);
        assert_eq!(measure(&big, &[]).await.unwrap().reserved_for_reply, 1024);
    }

    #[tokio::test]
    async fn measure_fails_plainly_when_the_engine_cannot_count() {
        let e = FakeEngine::new(2000);
        e.fail_counts(true);
        assert!(measure(&e, &[]).await.is_err());
    }

    #[tokio::test]
    async fn condense_keeps_system_prompt_and_recent_turns() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        e.push_reply("short notes");
        let cond = condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        assert_eq!(cond.summary, "short notes");
        assert_eq!(cond.first_message_id, ids[0]);
        let out = assembled(&s, c, ids[11], "sys");
        assert_eq!(out.len(), 1 + KEEP_RECENT);
        assert_eq!(out[0].role, Role::System);
        assert!(out[0].content.starts_with("sys\n\n"));
        assert!(out[0].content.ends_with("short notes"));
        let path = tree::path_to(&s, ids[11]).unwrap();
        for (got, want) in out[1..].iter().zip(&path[8..]) {
            assert_eq!(got.content, want.content);
        }
    }

    #[tokio::test]
    async fn a_marker_at_the_boundary_is_never_the_condensation_anchor() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        // u a u a u a u a, marker, u a u a: the range to condense ends at the marker.
        let mut ids = chat(&s, c, 8, 60);
        conversations::set_active_leaf(&s, c, ids[7]).unwrap();
        let k = conversations::insert_switch_marker(
            &s,
            c,
            &conversations::SwitchMarker {
                switch: "model".into(),
                to: "Qwen3.5 9B".into(),
                place: "remote".into(),
            },
        )
        .unwrap()
        .unwrap();
        let mut parent = k;
        for i in 0..4 {
            let mut m = NewMessage::user(c, Some(parent), &words(60, &format!("n{i}w")));
            if i % 2 == 1 {
                m.role = Role::Assistant;
            }
            parent = insert_message(&s, m).unwrap();
            ids.push(parent);
        }
        let leaf = parent;
        let e = FakeEngine::new(1000);
        e.push_reply("short notes");
        let cond = condense(&s, &e, c, leaf, "sys", 0).await.unwrap();
        assert_eq!(cond.first_message_id, ids[0]);
        assert_eq!(cond.last_message_id, ids[7], "not the marker {k:?}");
        let out = assembled(&s, c, leaf, "sys");
        assert_eq!(out.len(), 1 + KEEP_RECENT);
        assert!(out[0].content.ends_with("short notes"));
        // The marker is not in the summary request either.
        assert!(!user_text(&e.requests()[0]).contains("switched"));
    }

    #[tokio::test]
    async fn summary_request_uses_the_fixed_prompt_and_settings() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        e.push_reply("notes");
        condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        let r = &e.requests()[0];
        assert_eq!(
            r.messages[0],
            ChatMessage::new(Role::System, SUMMARY_PROMPT)
        );
        assert_eq!(r.messages[1].role, Role::User);
        assert!(user_text(r).starts_with("User: m0w0 m0w1"));
        assert!(user_text(r).contains("\nAssistant: m1w0"));
        assert_eq!(r.max_tokens, 400);
        assert!((r.temperature - 0.2).abs() < f32::EPSILON);
    }

    /// Only the newest summary reaches the model, so a second summary must
    /// keep the first one's facts. Without this line Qwen3.5 4B dropped
    /// them in 5 of 5 live runs; with it, in 0 of 5.
    #[test]
    fn summary_prompt_carries_the_earlier_summary_forward() {
        assert!(SUMMARY_PROMPT.contains("carry every fact from that summary"));
    }

    #[tokio::test]
    async fn condense_brings_usage_under_target() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        e.push_reply("short notes");
        let before = measure(&e, &assembled(&s, c, ids[11], "sys"))
            .await
            .unwrap();
        assert!(before.fraction() > CONDENSE_AT);
        condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        let after = measure(&e, &assembled(&s, c, ids[11], "sys"))
            .await
            .unwrap();
        assert!(after.fraction() <= CONDENSE_TARGET, "{}", after.fraction());
    }

    #[tokio::test]
    async fn condense_takes_no_more_than_the_target_needs() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 16, 30);
        let e = FakeEngine::new(1000);
        e.push_reply("short notes");
        let cond = condense(&s, &e, c, ids[15], "sys", 0).await.unwrap();
        // 6 oldest messages are enough; 12 were eligible
        assert_eq!(cond.last_message_id, ids[5]);
    }

    #[tokio::test]
    async fn condense_keeps_originals_in_db() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        for (i, id) in ids.iter().enumerate() {
            let m = conversations::get_message(&s, *id).unwrap();
            assert!(m.content.starts_with(&format!("m{i}w0")));
        }
    }

    #[tokio::test]
    async fn condense_is_atomic() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        e.push_script(vec![
            StreamEvent::Token("half".into()),
            StreamEvent::Token(" a".into()),
            StreamEvent::Error("engine died".into()),
        ]);
        let before = assembled(&s, c, ids[11], "sys");
        assert!(condense(&s, &e, c, ids[11], "sys", 0).await.is_err());
        assert!(conversations::condensations_for(&s, c).unwrap().is_empty());
        assert_eq!(assembled(&s, c, ids[11], "sys"), before);
        // an engine that fails outright leaves nothing behind either
        e.fail_with(Some("down"));
        assert!(condense(&s, &e, c, ids[11], "sys", 0).await.is_err());
        assert!(conversations::condensations_for(&s, c).unwrap().is_empty());
    }

    #[tokio::test]
    async fn blank_summary_is_an_error_and_writes_nothing() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        e.push_script(vec![
            StreamEvent::Token("  \n ".into()),
            StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false,
            },
        ]);
        let err = condense(&s, &e, c, ids[11], "sys", 0).await.unwrap_err();
        assert!(matches!(err, AppError::Engine(_)));
        assert!(conversations::condensations_for(&s, c).unwrap().is_empty());
    }

    #[tokio::test]
    async fn condense_with_too_few_messages_errors_plainly() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, KEEP_RECENT, 20);
        let e = FakeEngine::new(1000);
        let err = condense(&s, &e, c, ids[KEEP_RECENT - 1], "sys", 0)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            AppError::CannotCondense(CondenseReason::NotEnough)
        ));
        assert!(e.requests().is_empty());
    }

    #[tokio::test]
    async fn summary_request_is_capped_to_fit_the_context() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 14, 30);
        let e = FakeEngine::new(544);
        e.push_reply("notes");
        let cond = condense(&s, &e, c, ids[13], "sys", 0).await.unwrap();
        // oldest-first, and fewer than the 10 that were eligible
        assert_eq!(cond.first_message_id, ids[0]);
        assert_eq!(cond.last_message_id, ids[1]);
        let r = &e.requests()[0];
        let tokens = e.count_chat_tokens(&r.messages).await.unwrap();
        assert!(tokens + r.max_tokens <= 544, "{tokens}");
    }

    #[tokio::test]
    async fn condense_fails_when_even_the_smallest_range_cannot_fit() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 8, 30);
        let e = FakeEngine::new(450);
        let err = condense(&s, &e, c, ids[7], "sys", 0).await.unwrap_err();
        assert!(matches!(
            err,
            AppError::CannotCondense(CondenseReason::TooLong)
        ));
        assert!(conversations::condensations_for(&s, c).unwrap().is_empty());
    }

    #[tokio::test]
    async fn chained_condense_carries_the_earlier_summary_forward() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let e = FakeEngine::new(1000);
        e.push_reply("FIRSTSUM remembers alpha");
        let first = condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        let ids = extend(&s, c, &ids, 8, 20);
        e.push_reply("SECONDSUM");
        let second = condense(&s, &e, c, ids[19], "sys", 0).await.unwrap();
        let reqs = e.requests();
        assert!(user_text(&reqs[1]).contains("FIRSTSUM remembers alpha"));
        let path = tree::path_to(&s, ids[19]).unwrap();
        let first_idx = path
            .iter()
            .position(|m| m.id == first.last_message_id)
            .unwrap();
        assert_eq!(second.first_message_id, path[first_idx + 1].id);
        assert!(
            assembled(&s, c, ids[19], "sys")[0]
                .content
                .ends_with("SECONDSUM")
        );
    }

    #[test]
    fn needs_condense_when_it_would_fit_after_condensing() {
        // usable 3072, used 2600, next 600: over the window now, but it fits once older turns go
        assert_eq!(
            check(&usage(2600, 4096, 1024), 600),
            MemoryState::NeedsCondense
        );
        // bigger than the whole usable window: never fits
        assert_eq!(
            check(&usage(2600, 4096, 1024), 3100),
            MemoryState::TooBig {
                needed: 3100,
                available: 3072
            }
        );
    }

    #[tokio::test]
    async fn pending_input_raises_how_much_is_condensed() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 16, 30);
        let e = FakeEngine::new(1000);
        e.push_reply("short notes");
        let cond = condense(&s, &e, c, ids[15], "sys", 100).await.unwrap();
        // without pending input 6 messages were enough (ids[5]); with 100 more tokens
        // coming it takes 11, rounded down so the kept tail starts with a user message
        assert_eq!(cond.last_message_id, ids[9]);
    }

    #[tokio::test]
    async fn range_ends_on_an_assistant_message() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 17, 30);
        let e = FakeEngine::new(1000);
        let cond = condense(&s, &e, c, ids[16], "sys", 0).await.unwrap();
        // 7 would be enough, but ids[6] is a user message; stop one earlier
        assert_eq!(cond.last_message_id, ids[5]);
    }

    #[tokio::test]
    async fn rounding_is_skipped_when_no_user_boundary_exists() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let mut ids: Vec<MessageId> = Vec::new();
        for i in 0..8 {
            let mut m = NewMessage::user(c, ids.last().copied(), &words(30, &format!("a{i}w")));
            m.role = Role::Assistant;
            ids.push(insert_message(&s, m).unwrap());
        }
        let e = FakeEngine::new(1000);
        let cond = condense(&s, &e, c, ids[7], "sys", 0).await.unwrap();
        assert_eq!(cond.last_message_id, ids[0]);
    }

    #[tokio::test]
    async fn keep_recent_counts_sendable_messages_not_rows() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        for i in [9, 10, 11] {
            conversations::update_message_content(
                &s,
                ids[i],
                "boom",
                conversations::MessageStatus::Error,
            )
            .unwrap();
        }
        let e = FakeEngine::new(1000);
        let cond = condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        // the last 4 sendable messages are ids[5..=8]; ids[5] is an assistant turn,
        // so the range stops at ids[3] and the tail starts with user ids[4]
        assert_eq!(cond.last_message_id, ids[3]);
        let out = assembled(&s, c, ids[11], "sys");
        assert!(out.len() > KEEP_RECENT);
    }

    #[tokio::test]
    async fn too_few_and_too_long_have_different_plain_messages() {
        let a = AppError::CannotCondense(CondenseReason::NotEnough).to_string();
        let b = AppError::CannotCondense(CondenseReason::TooLong).to_string();
        assert_ne!(a, b);
        for m in [&a, &b] {
            // notebook language (spec §7.3): the recovery is a new page
            assert!(!m.contains('\u{2014}') && !m.contains("Nart") && !m.contains("chat"));
            assert!(m.contains("Start a new page"));
        }
    }

    fn attach_row(s: &Store, m: MessageId, name: &str, text: &str) {
        s.conn()
            .execute(
                "INSERT INTO attachments (message_id, filename, extracted_text, byte_size)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![m.0, name, text, text.len() as i64],
            )
            .unwrap();
    }

    fn attach_picture_row(s: &Store, m: MessageId, name: &str, jpeg: &[u8]) {
        s.conn()
            .execute(
                "INSERT INTO attachments
                     (message_id, filename, extracted_text, byte_size,
                      image, image_tokens, image_width, image_height)
                 VALUES (?1, ?2, '', ?3, ?4, 5, 10, 10)",
                rusqlite::params![m.0, name, jpeg.len() as i64, jpeg],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn the_summary_sees_file_text_when_the_request_fits() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 20);
        attach_row(&s, ids[0], "a.txt", &words(50, "filew"));
        let e = FakeEngine::new(1000);
        e.push_reply("notes");
        let (cond, trimmed) = condense_detailed(&s, &e, c, ids[11], "sys", 0)
            .await
            .unwrap();
        assert!(!trimmed);
        assert!(cond.last_message_id.0 >= ids[0].0);
        let asked = user_text(&e.requests()[0]);
        assert!(asked.contains("<file name=\"a.txt\">"), "{asked}");
        assert!(asked.contains("filew49"));
    }

    #[tokio::test]
    async fn the_summary_falls_back_to_file_names_when_text_does_not_fit() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 20);
        attach_row(&s, ids[0], "a.txt", &words(700, "filew"));
        let e = FakeEngine::new(1000);
        e.push_reply("notes");
        let (_, trimmed) = condense_detailed(&s, &e, c, ids[11], "sys", 0)
            .await
            .unwrap();
        assert!(trimmed, "the caller must say the contents were not kept");
        let asked = user_text(&e.requests()[0]);
        assert!(asked.contains("(Attached files: a.txt)"), "{asked}");
        assert!(!asked.contains("filew100"));
    }

    #[tokio::test]
    async fn a_picture_in_a_condensed_range_is_noted_without_its_bytes() {
        use base64::Engine as _;
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        let jpeg = b"\xFF\xD8\xFFpicture-bytes";
        attach_picture_row(&s, ids[0], "shot.png", jpeg);
        let e = FakeEngine::new(1000);
        e.push_reply("notes");
        condense(&s, &e, c, ids[11], "sys", 0).await.unwrap();
        let asked = user_text(&e.requests()[0]);
        assert!(asked.contains("[picture: shot.png]"), "{asked}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(jpeg);
        assert!(
            !asked.contains(&encoded),
            "summary must not carry picture bytes"
        );
    }

    #[tokio::test]
    async fn a_range_without_files_is_never_reported_as_trimmed() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "t", None, None).unwrap();
        let ids = chat(&s, c, 12, 60);
        // the only file sits in the part that is kept
        attach_row(&s, ids[10], "late.txt", &words(900, "z"));
        let e = FakeEngine::new(1000);
        e.push_reply("notes");
        let (_, trimmed) = condense_detailed(&s, &e, c, ids[11], "sys", 0)
            .await
            .unwrap();
        assert!(!trimmed);
    }
}
