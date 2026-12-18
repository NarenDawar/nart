//! A short speed check: the model writes a few dozen tokens and we time them.
//!
//! The result feeds the "runs well on your PC" estimates later (spec 6.4.1).
//! It is bounded in time (about 10 s by default) and can be skipped at any
//! moment through the cancellation token. Loading the model is not part of
//! the budget; only the writing is timed.

use super::{ChatMessage, ChatRequest, Engine, Role, StreamEvent};
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// The default time budget for the writing part of the check.
pub const BUDGET: Duration = Duration::from_secs(10);
/// How many tokens the check asks for.
const MAX_TOKENS: u32 = 64;
const PROMPT: &str =
    "Describe a slow walk through a quiet forest in early morning, in one short paragraph.";

/// Shown when nothing was written before the time ran out.
pub const MSG_TOO_SLOW: &str = "The speed check ran out of time before the model wrote anything. You can skip it and start writing.";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Calibration {
    /// Tokens written per second, after the first token arrived.
    pub tokens_per_sec: f32,
    /// Tokens written during the check.
    pub tokens: u32,
    /// How long the check took, first request to last token, in milliseconds.
    pub millis: u32,
    /// The engine runs on the processor only (the graphics start failed).
    #[serde(default)]
    pub cpu_only: bool,
    /// Parameters, in billions, of the model that was timed. The library
    /// scales the speed to other models by this. `None` for a check saved
    /// before this was recorded.
    #[serde(default)]
    pub model_params_b: Option<f32>,
}

/// Runs the check with the default budget.
pub async fn run(engine: &dyn Engine, cancel: CancellationToken) -> Result<Calibration> {
    run_with_budget(engine, BUDGET, cancel).await
}

/// Runs the check, stopping at `budget` with whatever was written by then.
/// Returns `Cancelled` when `cancel` fires (the user skipped it).
pub async fn run_with_budget(
    engine: &dyn Engine,
    budget: Duration,
    cancel: CancellationToken,
) -> Result<Calibration> {
    let req = ChatRequest {
        messages: vec![ChatMessage::new(Role::User, PROMPT)],
        max_tokens: MAX_TOKENS,
        temperature: 0.7,
        top_p: 0.9,
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        thinking_budget: None,
        tools: None,
    };
    let (tx, mut rx) = mpsc::channel(64);
    let inner = cancel.child_token();
    let started = Instant::now();
    let deadline = tokio::time::sleep(budget);
    tokio::pin!(deadline);
    let stream = engine.stream(req, tx, inner.clone());
    tokio::pin!(stream);
    let mut stream_done = false;

    let mut tokens = 0u32;
    let mut first: Option<Instant> = None;
    let mut last: Option<Instant> = None;
    let mut engine_count: Option<u32> = None;
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                inner.cancel();
                return Err(AppError::Cancelled);
            }
            _ = &mut deadline => {
                inner.cancel();
                break;
            }
            ev = rx.recv() => match ev {
                Some(StreamEvent::Token(_)) => {
                    let now = Instant::now();
                    tokens += 1;
                    first.get_or_insert(now);
                    last = Some(now);
                }
                Some(StreamEvent::Done { completion_tokens, .. }) => {
                    engine_count = Some(completion_tokens);
                    break;
                }
                Some(StreamEvent::Error(m)) => return Err(AppError::Engine(m)),
                Some(StreamEvent::Thinking(_)) => {}
                Some(StreamEvent::ToolCalls(_)) => {}
                None => break,
            },
            r = &mut stream, if !stream_done => {
                stream_done = true;
                if let Err(e) = r
                    && !matches!(e, AppError::Cancelled)
                {
                    // The error event, if any, is already queued; prefer the
                    // plain message it carries.
                    if let Ok(StreamEvent::Error(m)) = rx.try_recv() {
                        return Err(AppError::Engine(m));
                    }
                    return Err(e);
                }
            }
        }
    }
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    // Streamed pieces and engine tokens are close but not always equal;
    // the engine's own count wins when the reply finished.
    let tokens = engine_count.filter(|&n| n > 0).unwrap_or(tokens);
    let (Some(first), Some(last)) = (first, last) else {
        return Err(AppError::Engine(MSG_TOO_SLOW.into()));
    };
    let span = last.duration_since(first).as_secs_f32();
    let tokens_per_sec = if tokens >= 2 && span > 0.0 {
        (tokens - 1) as f32 / span
    } else {
        // One token, or all at once: fall back to the whole time.
        tokens as f32 / started.elapsed().as_secs_f32().max(0.001)
    };
    Ok(Calibration {
        tokens_per_sec,
        tokens,
        millis: u32::try_from(last.duration_since(started).as_millis()).unwrap_or(u32::MAX),
        cpu_only: false,
        model_params_b: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::FakeEngine;

    fn words(n: usize) -> String {
        (0..n)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[tokio::test]
    async fn measures_tokens_per_second() {
        let e = FakeEngine::new(4096);
        e.push_reply(&words(20));
        e.set_delay(Some(Duration::from_millis(10)));
        let c = run(&e, CancellationToken::new()).await.unwrap();
        assert_eq!(c.tokens, 20);
        // About 100 tokens/s with a 10 ms gap; allow for a slow test machine.
        assert!(c.tokens_per_sec > 10.0 && c.tokens_per_sec < 200.0, "{c:?}");
        assert!(!c.cpu_only);
        let req = &e.requests()[0];
        assert!(req.max_tokens <= 64);
    }

    #[tokio::test]
    async fn stops_at_the_budget_with_what_was_written() {
        let e = FakeEngine::new(4096);
        e.push_reply(&words(500));
        e.set_delay(Some(Duration::from_millis(20)));
        let t0 = Instant::now();
        let c = run_with_budget(&e, Duration::from_millis(400), CancellationToken::new())
            .await
            .unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert!(c.tokens >= 3 && c.tokens < 500, "{c:?}");
    }

    #[tokio::test]
    async fn calibration_can_be_skipped() {
        let e = FakeEngine::new(4096);
        e.push_reply(&words(500));
        e.set_delay(Some(Duration::from_millis(20)));
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            c2.cancel();
        });
        let t0 = Instant::now();
        let r = run(&e, cancel).await;
        assert!(matches!(r, Err(AppError::Cancelled)));
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn engine_error_is_passed_on_plainly() {
        let e = FakeEngine::new(4096);
        e.fail_with(Some("The model stopped."));
        let r = run(&e, CancellationToken::new()).await;
        assert!(matches!(r, Err(AppError::Engine(m)) if m == "The model stopped."));
    }

    #[tokio::test]
    async fn nothing_written_in_time_says_so() {
        let e = FakeEngine::new(4096);
        e.push_script(vec![]);
        let r = run_with_budget(&e, Duration::from_millis(200), CancellationToken::new()).await;
        assert!(matches!(r, Err(AppError::Engine(m)) if m == MSG_TOO_SLOW));
    }
}
