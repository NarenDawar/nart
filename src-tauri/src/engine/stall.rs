//! How long a streaming reply may stay silent before its engine counts as hung.
//!
//! A server goes quiet for two very different reasons:
//!
//! - **Reading the prompt.** llama-server (b12329, with `return_progress`)
//!   sends one `prompt_progress` event per prompt batch, and may hold back
//!   even the response headers until the first one. On a slow processor one
//!   batch can take minutes. Silence here is judged by how much work the
//!   server has in hand: the short idle limit plus a slow-but-working allowance
//!   per prompt token, capped.
//! - **Writing the reply.** Once the first reply token arrives, tokens come
//!   seconds apart at worst, so the plain idle limit applies.
//!
//! `StallWatch` follows one reply and says which limit applies right now.
//! The stream loop asks `limit()` before each read and feeds it every `data:`
//! payload. It knows nothing about HTTP, so any OpenAI-style stream (the
//! local sidecar, a remote engine) can use it.
//!
//! ## The progress event
//!
//! `{"choices":[],"prompt_progress":{"total":T,"cache":C,"processed":P,"time_ms":M}}`
//! where `T` is the prompt's token count, `C` the tokens reused from the
//! cache, and `P` the tokens done so far, counting the cached ones. The
//! prompt is fully processed when `P >= T`.
//!
//! Upstream sends the event when a batch is queued, before the server
//! decodes it, so even the "fully processed" event is followed by one batch of
//! work. The silence allowed after any progress event is therefore sized by
//! the batch that event just reported, which also covers a server that
//! reports after decoding instead (its next batch is no bigger).

use super::ChatMessage;
use serde_json::Value;
use std::time::Duration;

/// The limits a `StallWatch` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StallPolicy {
    /// Silence allowed while the reply is being written, and the floor for
    /// every other silence.
    pub idle: Duration,
    /// Extra silence allowed for each prompt token the server is working
    /// through: the slowest prompt speed treated as working (2 tokens/s).
    pub per_token: Duration,
    /// No silence is ever allowed longer than this, however big the prompt.
    pub cap: Duration,
}

impl StallPolicy {
    /// The limits for the local engine.
    pub(crate) const DEFAULT: Self = Self {
        idle: Duration::from_secs(60),
        per_token: Duration::from_millis(500),
        cap: Duration::from_secs(600),
    };

    /// The limits for a remote engine: the network door's 120 s idle limit
    /// once the reply is being written (`net::remote::REMOTE_IDLE_TIMEOUT`),
    /// and before that the same prompt allowance and cap as locally, so a
    /// queue or network wait before the first token is not a hang.
    pub(crate) const REMOTE: Self = Self {
        idle: crate::net::remote::REMOTE_IDLE_TIMEOUT,
        per_token: Duration::from_millis(500),
        cap: Duration::from_secs(600),
    };

    /// The silence allowed while the server works through `tokens` tokens.
    pub(crate) fn for_tokens(&self, tokens: u64) -> Duration {
        let n = u32::try_from(tokens).unwrap_or(u32::MAX);
        let allowed = self.idle.saturating_add(self.per_token.saturating_mul(n));
        allowed.min(self.cap).max(self.idle)
    }
}

/// The most prompt tokens a server takes in one batch before its first
/// progress event: b12329's default `-b`. The processor path uses 256, but
/// the client cannot tell which path the server is on, so it assumes the
/// larger one.
pub(crate) const MAX_BATCH: u64 = 2048;

/// A generous guess at a chat request's prompt size, in tokens, made before
/// the server has said. Three bytes of UTF-8 per token overcounts English
/// (about four characters per token) and roughly matches Chinese or Japanese
/// (three bytes per character, about one token each). Each message adds a
/// little for the chat template's markers.
pub(crate) fn estimate_prompt_tokens(messages: &[ChatMessage]) -> u64 {
    let bytes: usize = messages.iter().map(|m| m.content.len()).sum();
    bytes as u64 / 3 + 16 * messages.len() as u64 + 32
}

/// Follows one reply and says how long it may stay silent right now.
#[derive(Debug)]
pub(crate) struct StallWatch {
    policy: StallPolicy,
    limit: Duration,
    /// The reply has started: a token (or the end) arrived.
    writing: bool,
    /// `processed` from the last progress event.
    processed: Option<u64>,
}

impl StallWatch {
    /// A watch for a reply whose prompt is about `prompt_tokens` long. Until
    /// the server reports progress, the limit covers its first batch.
    pub(crate) fn new(policy: StallPolicy, prompt_tokens: u64) -> Self {
        Self {
            policy,
            limit: policy.for_tokens(prompt_tokens.min(MAX_BATCH)),
            writing: false,
            processed: None,
        }
    }

    /// How long the next read may wait. Each byte from the server restarts it.
    pub(crate) fn limit(&self) -> Duration {
        self.limit
    }

    /// Whether the reply had started when the server went quiet.
    pub(crate) fn writing(&self) -> bool {
        self.writing
    }

    /// Takes one `data:` payload from the stream.
    pub(crate) fn observe(&mut self, data: &str) {
        if self.writing {
            return;
        }
        if data == "[DONE]" {
            self.start_writing();
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            return;
        };
        if let Some(p) = v.get("prompt_progress") {
            self.on_progress(p);
        }
        if let Some(choice) = v["choices"].get(0) {
            let delta = &choice["delta"];
            let text = |k: &str| delta[k].as_str().is_some_and(|s| !s.is_empty());
            // A role-only first chunk is not a token; text or an end is.
            if text("content") || text("reasoning_content") || !choice["finish_reason"].is_null() {
                self.start_writing();
            }
        }
    }

    fn start_writing(&mut self) {
        self.writing = true;
        self.limit = self.policy.idle;
    }

    fn on_progress(&mut self, p: &Value) {
        // An event of another shape still shows the server is alive; the
        // current limit stands.
        let (Some(total), Some(done)) = (p["total"].as_u64(), p["processed"].as_u64()) else {
            return;
        };
        let cache = p["cache"].as_u64().unwrap_or(0);
        let before = self.processed.unwrap_or(0).max(cache);
        self.processed = Some(done);
        let batch = done.saturating_sub(before);
        let remaining = total.saturating_sub(done);
        self.limit = if batch > 0 {
            self.policy.for_tokens(batch)
        } else {
            // A repeated event reports no new batch, so the batch it repeats
            // may still be decoding: never shorten the wait, and allow for
            // what is left.
            self.limit
                .max(self.policy.for_tokens(remaining.min(MAX_BATCH)))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Role;
    use serde_json::json;

    const P: StallPolicy = StallPolicy::DEFAULT;

    fn progress(total: u64, cache: u64, processed: u64) -> String {
        json!({"choices":[],"prompt_progress":{"total":total,"cache":cache,"processed":processed,"time_ms":5}})
            .to_string()
    }

    fn token(t: &str) -> String {
        json!({"choices":[{"index":0,"finish_reason":null,"delta":{"content":t}}]}).to_string()
    }

    #[test]
    fn allowance_grows_with_work_and_is_capped() {
        assert_eq!(P.for_tokens(0), Duration::from_secs(60));
        assert_eq!(P.for_tokens(256), Duration::from_secs(60 + 128));
        assert_eq!(P.for_tokens(2048), Duration::from_secs(600));
        assert_eq!(P.for_tokens(u64::MAX), Duration::from_secs(600));
    }

    #[test]
    fn cap_below_idle_never_shortens_idle() {
        let p = StallPolicy {
            cap: Duration::from_secs(1),
            ..P
        };
        assert_eq!(p.for_tokens(1000), Duration::from_secs(60));
    }

    #[test]
    fn first_wait_covers_one_batch_of_the_estimated_prompt() {
        assert_eq!(StallWatch::new(P, 40).limit(), P.for_tokens(40));
        assert_eq!(StallWatch::new(P, 50_000).limit(), P.for_tokens(MAX_BATCH));
    }

    #[test]
    fn estimate_overcounts_english_and_counts_every_message() {
        let m = |s: &str| ChatMessage::new(Role::User, s);
        // 1200 characters of English is about 300 tokens.
        assert!(estimate_prompt_tokens(&[m(&"word ".repeat(240))]) >= 400);
        assert!(
            estimate_prompt_tokens(&[m("hi"), m("there")]) > estimate_prompt_tokens(&[m("hi")])
        );
    }

    #[test]
    fn each_progress_event_sizes_the_next_wait_by_its_batch() {
        let mut w = StallWatch::new(P, 5000);
        w.observe(&progress(1000, 0, 256));
        assert_eq!(w.limit(), P.for_tokens(256));
        w.observe(&progress(1000, 0, 512));
        assert_eq!(w.limit(), P.for_tokens(256));
        // The last batch is smaller; even "fully processed" leaves it to decode.
        w.observe(&progress(1000, 0, 1000));
        assert_eq!(w.limit(), P.for_tokens(488));
        assert!(!w.writing());
    }

    #[test]
    fn cached_tokens_are_not_counted_as_work() {
        let mut w = StallWatch::new(P, 5000);
        w.observe(&progress(1000, 900, 1000));
        assert_eq!(w.limit(), P.for_tokens(100));
    }

    #[test]
    fn a_repeated_event_never_shortens_the_wait() {
        let mut w = StallWatch::new(P, 5000);
        w.observe(&progress(1000, 0, 256));
        w.observe(&progress(1000, 0, 256));
        assert_eq!(w.limit(), P.for_tokens(744));
        // A repeated "fully processed" keeps the last batch's allowance
        // instead of dropping to the idle limit.
        let mut w = StallWatch::new(P, 5000);
        w.observe(&progress(1000, 0, 744));
        w.observe(&progress(1000, 0, 1000));
        assert_eq!(w.limit(), P.for_tokens(256));
        w.observe(&progress(1000, 0, 1000));
        assert_eq!(w.limit(), P.for_tokens(256));
        assert!(!w.writing());
    }

    #[test]
    fn first_token_switches_to_the_idle_limit_for_good() {
        let mut w = StallWatch::new(P, 5000);
        w.observe(&progress(1000, 0, 1000));
        w.observe(&token("Hi"));
        assert!(w.writing());
        assert_eq!(w.limit(), P.idle);
        // Late progress events cannot lengthen the limit again.
        w.observe(&progress(2000, 0, 1500));
        assert_eq!(w.limit(), P.idle);
    }

    #[test]
    fn role_only_and_odd_chunks_do_not_count_as_tokens() {
        let mut w = StallWatch::new(P, 5000);
        let before = w.limit();
        w.observe(&json!({"choices":[{"delta":{"role":"assistant","content":null}}]}).to_string());
        w.observe(&json!({"choices":[],"prompt_progress":{"weird":true}}).to_string());
        w.observe("not json");
        assert!(!w.writing());
        assert_eq!(w.limit(), before);
    }

    #[test]
    fn thinking_text_or_an_end_counts_as_writing() {
        let mut w = StallWatch::new(P, 5000);
        w.observe(&json!({"choices":[{"delta":{"reasoning_content":"hmm"}}]}).to_string());
        assert!(w.writing());
        let mut w = StallWatch::new(P, 5000);
        w.observe(&json!({"choices":[{"finish_reason":"stop","delta":{}}]}).to_string());
        assert!(w.writing());
        let mut w = StallWatch::new(P, 5000);
        w.observe("[DONE]");
        assert!(w.writing());
    }
}
