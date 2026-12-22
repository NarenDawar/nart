//! A scripted engine for tests (ruling R3).
//!
//! - Tokens are counted as whitespace-separated words. `count_chat_tokens` is
//!   the sum of the words in every message's content (no template overhead).
//! - Each `stream` call plays the next queued script, in order. A script is a
//!   list of `StreamEvent`s sent exactly as given, so a script that ends in
//!   `StreamEvent::Error(..)` simulates the engine dying mid-reply (the call
//!   then also returns `Err(AppError::Engine)`, like the real engine). With
//!   the queue empty a call plays `[Token("ok"), Done { completion_tokens: 1 }]`.
//! - `fail_with(Some(msg))` makes every `stream` call fail at once: it sends
//!   `Error(msg)`, returns `Err(AppError::Engine(msg))`, and plays no script.
//!   `fail_counts(true)` makes the two count calls fail the same way.
//! - Cancellation is checked before each event; a cancelled call returns
//!   `Err(AppError::Cancelled)` and sends nothing more.
//! - Every request is recorded; read them with `requests()`.
//! - `set_delay(Some(d))` waits `d` after each event, so tests can act
//!   mid-reply (stop it, read what was saved so far).

use super::{ChatMessage, ChatRequest, Engine, StreamEvent};
use crate::error::{AppError, Result};
use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Clones share one script queue, request log and switches, so a test can
/// keep a handle to an engine it gave away (for example to a fake launcher).
#[derive(Clone)]
pub struct FakeEngine {
    context_size: u32,
    vision: bool,
    tools: bool,
    scripts: Arc<Mutex<VecDeque<Vec<StreamEvent>>>>,
    fail: Arc<Mutex<Option<String>>>,
    fail_counts: Arc<Mutex<bool>>,
    requests: Arc<Mutex<Vec<ChatRequest>>>,
    delay: Arc<Mutex<Option<Duration>>>,
    chat_counts: Arc<Mutex<usize>>,
}

fn words(text: &str) -> u32 {
    text.split_whitespace().count() as u32
}

impl FakeEngine {
    pub fn new(context_size: u32) -> Self {
        Self {
            context_size,
            vision: false,
            tools: false,
            scripts: Arc::default(),
            fail: Arc::default(),
            fail_counts: Arc::default(),
            requests: Arc::default(),
            delay: Arc::default(),
            chat_counts: Arc::default(),
        }
    }

    /// How many times a whole conversation was sent to be counted.
    pub fn chat_counts(&self) -> usize {
        *self.chat_counts.lock().unwrap()
    }

    pub fn with_vision(mut self, on: bool) -> Self {
        self.vision = on;
        self
    }

    pub fn with_tools(mut self, on: bool) -> Self {
        self.tools = on;
        self
    }

    /// Queues the events the next `stream` call sends.
    pub fn push_script(&self, events: Vec<StreamEvent>) -> &Self {
        self.scripts.lock().unwrap().push_back(events);
        self
    }

    /// Queues a reply of one `Token` per word of `text` (each but the first
    /// with a leading space), then `Done`.
    pub fn push_reply(&self, text: &str) -> &Self {
        let mut events: Vec<StreamEvent> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| {
                StreamEvent::Token(if i == 0 {
                    w.to_string()
                } else {
                    format!(" {w}")
                })
            })
            .collect();
        events.push(StreamEvent::Done {
            completion_tokens: words(text),
            length_limited: false,
        });
        self.push_script(events)
    }

    /// `Some(msg)`: every `stream` call fails at once with `msg`. `None` turns it off.
    pub fn fail_with(&self, msg: Option<&str>) -> &Self {
        *self.fail.lock().unwrap() = msg.map(str::to_string);
        self
    }

    /// Makes `count_tokens` and `count_chat_tokens` return `AppError::Engine`.
    pub fn fail_counts(&self, on: bool) -> &Self {
        *self.fail_counts.lock().unwrap() = on;
        self
    }

    /// `Some(d)`: wait `d` after every streamed event. `None` turns it off.
    pub fn set_delay(&self, d: Option<Duration>) -> &Self {
        *self.delay.lock().unwrap() = d;
        self
    }

    /// Every request `stream` received, oldest first.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn check_counts(&self) -> Result<()> {
        if *self.fail_counts.lock().unwrap() {
            return Err(AppError::Engine("The fake engine was told to fail.".into()));
        }
        Ok(())
    }
}

#[async_trait]
impl Engine for FakeEngine {
    fn context_size(&self) -> u32 {
        self.context_size
    }

    fn sees_pictures(&self) -> bool {
        self.vision
    }

    async fn uses_tools(&self) -> bool {
        self.tools
    }

    async fn count_tokens(&self, text: &str) -> Result<u32> {
        self.check_counts()?;
        Ok(words(text))
    }

    async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32> {
        *self.chat_counts.lock().unwrap() += 1;
        self.check_counts()?;
        Ok(msgs.iter().map(|m| words(&m.content)).sum())
    }

    async fn stream(
        &self,
        req: ChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<()> {
        self.requests.lock().unwrap().push(req);
        let fail = self.fail.lock().unwrap().clone();
        if let Some(msg) = fail {
            let _ = tx.send(StreamEvent::Error(msg.clone())).await;
            return Err(AppError::Engine(msg));
        }
        let script = self.scripts.lock().unwrap().pop_front().unwrap_or_else(|| {
            vec![
                StreamEvent::Token("ok".into()),
                StreamEvent::Done {
                    completion_tokens: 1,
                    length_limited: false,
                },
            ]
        });
        for ev in script {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            let err = match &ev {
                StreamEvent::Error(m) => Some(m.clone()),
                _ => None,
            };
            if tx.send(ev).await.is_err() {
                return Err(AppError::Cancelled);
            }
            if let Some(m) = err {
                return Err(AppError::Engine(m));
            }
            let delay = *self.delay.lock().unwrap();
            match delay {
                Some(d) => tokio::time::sleep(d).await,
                None => tokio::task::yield_now().await,
            }
        }
        Ok(())
    }
}

/// A fake engine answers every page: tests of the chat service need no router.
#[async_trait]
impl super::EngineSource for FakeEngine {
    async fn engine_for(
        &self,
        _page: Option<crate::store::conversations::ConversationId>,
    ) -> Result<Arc<dyn Engine>> {
        Ok(Arc::new(self.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Role;

    fn req(text: &str) -> ChatRequest {
        ChatRequest {
            messages: vec![ChatMessage::new(Role::User, text)],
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

    async fn collect(e: &FakeEngine, cancel: CancellationToken) -> (Vec<StreamEvent>, Result<()>) {
        let (tx, mut rx) = mpsc::channel(64);
        let r = e.stream(req("hi"), tx, cancel).await;
        let mut out = vec![];
        while let Some(ev) = rx.recv().await {
            out.push(ev);
        }
        (out, r)
    }

    #[tokio::test]
    async fn counts_words() {
        let e = FakeEngine::new(4096);
        assert_eq!(e.count_tokens("  hello  big world ").await.unwrap(), 3);
        let msgs = [
            ChatMessage::new(Role::System, "be kind"),
            ChatMessage::new(Role::User, "hello there friend"),
        ];
        assert_eq!(e.count_chat_tokens(&msgs).await.unwrap(), 5);
        assert_eq!(e.context_size(), 4096);
    }

    #[tokio::test]
    async fn plays_scripts_in_order_then_default() {
        let e = FakeEngine::new(4096);
        e.push_reply("hello big world");
        let (ev, r) = collect(&e, CancellationToken::new()).await;
        assert!(r.is_ok());
        assert_eq!(
            ev,
            vec![
                StreamEvent::Token("hello".into()),
                StreamEvent::Token(" big".into()),
                StreamEvent::Token(" world".into()),
                StreamEvent::Done {
                    completion_tokens: 3,
                    length_limited: false
                },
            ]
        );
        let (ev, _) = collect(&e, CancellationToken::new()).await;
        assert_eq!(
            ev.last(),
            Some(&StreamEvent::Done {
                completion_tokens: 1,
                length_limited: false
            })
        );
        assert_eq!(e.requests().len(), 2);
    }

    #[tokio::test]
    async fn scripted_error_simulates_engine_dying() {
        let e = FakeEngine::new(4096);
        e.push_script(vec![
            StreamEvent::Token("partial".into()),
            StreamEvent::Error("gone".into()),
            StreamEvent::Token("never sent".into()),
        ]);
        let (ev, r) = collect(&e, CancellationToken::new()).await;
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[1], StreamEvent::Error("gone".into()));
        assert!(matches!(r, Err(AppError::Engine(_))));
    }

    #[tokio::test]
    async fn fail_switch_fails_streams_and_counts() {
        let e = FakeEngine::new(4096);
        e.fail_with(Some("nope")).fail_counts(true);
        let (ev, r) = collect(&e, CancellationToken::new()).await;
        assert_eq!(ev, vec![StreamEvent::Error("nope".into())]);
        assert!(matches!(r, Err(AppError::Engine(m)) if m == "nope"));
        assert!(e.count_tokens("a").await.is_err());
        e.fail_with(None).fail_counts(false);
        assert!(collect(&e, CancellationToken::new()).await.1.is_ok());
        assert!(e.count_tokens("a").await.is_ok());
    }

    #[tokio::test]
    async fn cancelled_sends_nothing() {
        let e = FakeEngine::new(4096);
        let c = CancellationToken::new();
        c.cancel();
        let (ev, r) = collect(&e, c).await;
        assert!(ev.is_empty());
        assert!(matches!(r, Err(AppError::Cancelled)));
    }
}
