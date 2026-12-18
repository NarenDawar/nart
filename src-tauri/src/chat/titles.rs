//! Naming a conversation after its first exchange.
//!
//! The active model is asked for a short title once the first reply is done.
//! Whatever it writes is cleaned up and capped at `MAX_WORDS`; if it fails or
//! writes nothing usable, the first words of the user's message are used.
//! Titling never fails a send.

use crate::engine::{ChatMessage, ChatRequest, Engine, Role, StreamEvent};
use crate::error::{AppError, Result};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Title of a conversation that has not been named yet (spec section 7 wording).
pub const DEFAULT_TITLE: &str = "New page";
/// Exact request sent to the model; the wording comes from the plan.
pub const TITLE_PROMPT: &str = "Write a title of at most 6 words for this conversation, no quotes.";
pub const TITLE_MAX_TOKENS: u32 = 16;
pub const MAX_WORDS: usize = 6;
/// How much of the question and of the reply the title request quotes. This
/// is a side request with its own small prompt, not the conversation's
/// context, so shortening it here hides nothing from the user.
const EXCERPT_CHARS: usize = 1500;

fn excerpt(text: &str) -> String {
    text.chars().take(EXCERPT_CHARS).collect()
}

fn is_edge_junk(c: char) -> bool {
    c.is_whitespace()
        || c.is_ascii_punctuation()
        || "\u{201C}\u{201D}\u{2018}\u{2019}\u{00AB}\u{00BB}\u{2026}\u{2013}\u{2014}".contains(c)
}

/// Words of `text`, at most `MAX_WORDS`, with quotes and punctuation trimmed
/// from both ends. `None` when nothing is left.
fn cap_words(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().take(MAX_WORDS).collect();
    let joined = words.join(" ");
    let out = joined.trim_matches(is_edge_junk);
    (!out.is_empty()).then(|| out.to_string())
}

/// Clean up what the model wrote: first non-empty line, no "Title:" lead-in,
/// no double quotes anywhere, no quotes, punctuation or whitespace at either
/// end, at most `MAX_WORDS` words.
pub fn clean(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let line = line.trim_matches(is_edge_junk);
    let line = match line.get(..6) {
        Some(head) if head.eq_ignore_ascii_case("title:") => &line[6..],
        _ => line,
    };
    let unquoted: String = line
        .chars()
        .filter(|c| !matches!(c, '"' | '\u{201C}' | '\u{201D}' | '`'))
        .collect();
    cap_words(unquoted.trim_matches(is_edge_junk))
}

/// The first `MAX_WORDS` words of the user's message, or `DEFAULT_TITLE`.
pub fn fallback(user_text: &str) -> String {
    let first_line = user_text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    cap_words(first_line).unwrap_or_else(|| DEFAULT_TITLE.to_string())
}

fn title_request(user_text: &str, reply: &str) -> ChatRequest {
    ChatRequest {
        messages: vec![
            ChatMessage::new(Role::User, excerpt(user_text)),
            ChatMessage::new(Role::Assistant, excerpt(reply)),
            ChatMessage::new(Role::User, TITLE_PROMPT),
        ],
        max_tokens: TITLE_MAX_TOKENS,
        temperature: 0.3,
        top_p: 0.9,
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        thinking_budget: None,
        tools: None,
    }
}

pub(crate) async fn ask(engine: &dyn Engine, req: ChatRequest) -> Result<String> {
    let (tx, mut rx) = mpsc::channel(32);
    let run = engine.stream(req, tx, CancellationToken::new());
    let collect = async {
        let mut text = String::new();
        let mut failed = false;
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::Token(t) => text.push_str(&t),
                StreamEvent::Done { .. } => {}
                StreamEvent::Error(_) => failed = true,
                StreamEvent::Thinking(_) => {}
                StreamEvent::ToolCalls(_) => {}
            }
        }
        (text, failed)
    };
    let (res, (text, failed)) = tokio::join!(run, collect);
    res?;
    if failed {
        return Err(AppError::Engine("The title request failed.".into()));
    }
    Ok(text)
}

/// A title for a conversation that starts with `user_text` and `reply`.
/// Never fails: falls back to the first words of `user_text`.
pub async fn generate(engine: &dyn Engine, user_text: &str, reply: &str) -> String {
    match ask(engine, title_request(user_text, reply)).await {
        Ok(raw) => clean(&raw).unwrap_or_else(|| fallback(user_text)),
        Err(_) => fallback(user_text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::FakeEngine;

    #[test]
    fn clean_strips_quotes_punctuation_and_caps_words() {
        assert_eq!(
            clean("\"Baking Sourdough Bread At Home Tonight Easily.\"").as_deref(),
            Some("Baking Sourdough Bread At Home Tonight")
        );
        assert_eq!(
            clean("  Title: Rust lifetimes  \n").as_deref(),
            Some("Rust lifetimes")
        );
        assert_eq!(
            clean("\u{201C}Moving to Lisbon\u{201D}").as_deref(),
            Some("Moving to Lisbon")
        );
        assert_eq!(
            clean("\n\n**Tax questions**\nmore").as_deref(),
            Some("Tax questions")
        );
        assert_eq!(
            clean("one two three four five six,").as_deref(),
            Some("one two three four five six")
        );
        assert_eq!(clean("Don't panic").as_deref(), Some("Don't panic"));
        assert_eq!(clean("  \"\" ... "), None);
        assert_eq!(clean(""), None);
    }

    #[test]
    fn fallback_uses_first_words_or_default() {
        assert_eq!(
            fallback("how do I feed my sourdough starter every day?"),
            "how do I feed my sourdough"
        );
        assert_eq!(fallback("Why?"), "Why");
        assert_eq!(fallback("   \n  "), DEFAULT_TITLE);
    }

    #[tokio::test]
    async fn generate_cleans_reply_and_falls_back_on_error() {
        let e = FakeEngine::new(4096);
        e.push_reply("Feeding a sourdough starter.");
        assert_eq!(
            generate(&e, "how do I feed it", "Like this").await,
            "Feeding a sourdough starter"
        );
        let req = &e.requests()[0];
        assert_eq!(req.max_tokens, TITLE_MAX_TOKENS);
        assert_eq!(req.messages.last().unwrap().content, TITLE_PROMPT);

        e.push_script(vec![StreamEvent::Error("gone".into())]);
        assert_eq!(
            generate(&e, "plan a trip to Porto in May please", "ok").await,
            "plan a trip to Porto in"
        );
        e.push_reply("  ");
        assert_eq!(generate(&e, "hello", "hi").await, "hello");
    }
}
