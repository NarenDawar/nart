//! Offering an "About you" fact when the person says something about themselves.
//!
//! After a reply is done, a message that looks like a statement about the
//! person is sent to the model as a small side request. If the model writes a
//! lasting fact that is not saved yet, it is offered to the page; the person
//! decides whether to keep it. Suggesting never fails a reply.

use crate::chat::titles;
use crate::engine::{ChatMessage, ChatRequest, Engine, Role};
use crate::store::Store;
use crate::store::about::{self, MAX_FACT_CHARS, MAX_FACTS};

/// Phrases that mark a message as a statement about the person (lowercase).
pub const TRIGGERS: &[&str] = &[
    "i'm ",
    "i am ",
    "my name is",
    "call me ",
    "i prefer",
    "i like ",
    "i love ",
    "i hate ",
    "i don't eat",
    "i do not eat",
    "i live ",
    "i work ",
    "i write in",
    "i always ",
    "i never ",
    "from now on",
    "please always",
];
pub const SUGGEST_PROMPT: &str = "Read the user's message. If it states a lasting fact about the user that would help in future, unrelated conversations (diet, where they live, their job, languages, how they like answers written, their name), write that one fact in the first person in under 15 words, for example: I'm vegetarian. Otherwise reply with exactly NONE.";
pub const SUGGEST_MAX_TOKENS: u32 = 40;
const EXCERPT_CHARS: usize = 1000;

fn excerpt(text: &str) -> String {
    text.chars().take(EXCERPT_CHARS).collect()
}

/// Whether `text` looks like a statement about the person: lowercase it, turn
/// `\u{2019}` into `'`, pad with a leading space, and check whether it contains
/// any `TRIGGERS` entry preceded by a space or the start.
pub fn looks_personal(text: &str) -> bool {
    // Line breaks, tabs, quotes and brackets count as spaces, so a statement
    // that starts a line or a quote is still found.
    let lowered: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| {
            if c.is_whitespace() || "\"(*-".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let padded = format!(" {lowered}");
    TRIGGERS.iter().any(|t| padded.contains(&format!(" {t}")))
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201C}' | '\u{201D}' | '\'' | '`')
}

/// `line` with a leading "Fact:" (any case) removed.
fn strip_fact(line: &str) -> &str {
    match line.get(..5) {
        Some(head) if head.eq_ignore_ascii_case("fact:") => &line[5..],
        _ => line,
    }
}

/// Cleans the model's answer: first non-empty line, trimmed, surrounding quotes
/// (`" \u{201C} \u{201D} ' \``) and leading "Fact:" (any case) removed, trimmed
/// again. `None` when empty, when it equals "NONE" ignoring case and a trailing
/// period, or when longer than `MAX_FACT_CHARS` chars.
pub fn clean(raw: &str) -> Option<String> {
    let mut line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    loop {
        let before = line;
        line = line.trim_matches(is_quote);
        line = strip_fact(line);
        line = line.trim();
        if line == before {
            break;
        }
    }
    if line.is_empty() {
        return None;
    }
    if line.trim_end_matches('.').eq_ignore_ascii_case("none") {
        return None;
    }
    if line.chars().count() > MAX_FACT_CHARS {
        return None;
    }
    Some(line.to_string())
}

/// The request: the suggestion prompt, then the start of the user's message.
fn request(user_text: &str) -> ChatRequest {
    ChatRequest {
        messages: vec![
            ChatMessage::new(Role::System, SUGGEST_PROMPT),
            ChatMessage::new(Role::User, excerpt(user_text)),
        ],
        max_tokens: SUGGEST_MAX_TOKENS,
        temperature: 0.0,
        top_p: 1.0,
        top_k: None,
        min_p: None,
        repeat_penalty: None,
        thinking_budget: None,
        tools: None,
    }
}

/// The fact to offer, or `None`. Never errors.
pub async fn suggest(store: &Store, engine: &dyn Engine, user_text: &str) -> Option<String> {
    if !about::enabled(store) {
        return None;
    }
    if about::list(store).ok()?.len() >= MAX_FACTS {
        return None;
    }
    if !looks_personal(user_text) {
        return None;
    }
    let raw = titles::ask(engine, request(user_text)).await.ok()?;
    let fact = clean(&raw)?;
    if about::is_saved(store, &fact).unwrap_or(true) {
        return None;
    }
    Some(fact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::FakeEngine;
    use crate::store::about::{add, set_enabled};
    use crate::store::testutil::fresh;

    #[test]
    fn looks_personal_matches_statements_about_the_person() {
        for text in [
            "I'm vegetarian",
            "Hi! I am a nurse",
            "i\u{2019}m from Leeds",
            "Please always answer briefly",
            "Quick question.\nI'm vegan, any ideas?",
            "(I live in Oslo)",
        ] {
            assert!(looks_personal(text), "{text:?}");
        }
        for text in [
            "Is Rust fast?",
            "Summarise this: time is money",
            "Write a poem about Miami",
        ] {
            assert!(!looks_personal(text), "{text:?}");
        }
    }

    #[test]
    fn clean_strips_quotes_and_the_none_answer() {
        assert_eq!(clean("I'm vegetarian.").as_deref(), Some("I'm vegetarian."));
        assert_eq!(
            clean("\"I live in Leeds.\"").as_deref(),
            Some("I live in Leeds.")
        );
        assert_eq!(clean("NONE"), None);
        assert_eq!(clean("none."), None);
        assert_eq!(clean(""), None);
        assert_eq!(clean(&"x".repeat(200)), None);
        assert_eq!(
            clean("Fact: I work nights.\nextra").as_deref(),
            Some("I work nights.")
        );
    }

    #[tokio::test]
    async fn suggest_returns_the_cleaned_fact() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        engine.push_reply("I'm vegetarian.");
        assert_eq!(
            suggest(&store, &engine, "I'm vegetarian").await.as_deref(),
            Some("I'm vegetarian.")
        );
        let req = &engine.requests()[0];
        assert_eq!(req.max_tokens, SUGGEST_MAX_TOKENS);
        assert_eq!(req.temperature, 0.0);
        assert_eq!(req.messages[0].content, SUGGEST_PROMPT);
        assert_eq!(req.messages[1].content, "I'm vegetarian");
    }

    #[tokio::test]
    async fn suggest_is_none_when_disabled_or_full_without_asking() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);

        set_enabled(&store, false).unwrap();
        assert_eq!(suggest(&store, &engine, "I'm vegetarian").await, None);
        assert!(engine.requests().is_empty());

        set_enabled(&store, true).unwrap();
        for i in 0..MAX_FACTS {
            add(&store, &format!("fact {i}")).unwrap();
        }
        assert_eq!(suggest(&store, &engine, "I'm vegetarian").await, None);
        assert!(engine.requests().is_empty());
    }

    #[tokio::test]
    async fn suggest_is_none_when_not_personal_and_does_not_ask() {
        let (_d, _k, store) = fresh();
        let engine = FakeEngine::new(4096);
        assert_eq!(suggest(&store, &engine, "Is Rust fast?").await, None);
        assert!(engine.requests().is_empty());
    }

    #[tokio::test]
    async fn suggest_is_none_when_the_fact_is_already_saved() {
        let (_d, _k, store) = fresh();
        add(&store, "I'm vegetarian.").unwrap();
        let engine = FakeEngine::new(4096);
        engine.push_reply("I'm vegetarian.");
        assert_eq!(suggest(&store, &engine, "I'm vegetarian").await, None);
    }
}
