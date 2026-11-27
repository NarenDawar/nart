//! Turning a branch of the conversation into the messages sent to the model.

use crate::engine::ChatMessage;
use crate::store::conversations::{Condensation, Message, MessageStatus, Role};

/// Exact lead-in for a condensation summary (spec section 6.3).
pub const SUMMARY_PREFIX: &str = "Summary of the earlier conversation:\n";

/// Whether a message is worth sending to the model.
///
/// Rule: messages with status `Error` are dropped (they hold no real reply),
/// and so is anything whose text is empty or only whitespace (an
/// interrupted, stopped or still-streaming message with nothing written yet).
/// An interrupted or stopped message with partial text is kept, because that
/// is what the user saw.
fn is_sendable(m: &Message) -> bool {
    m.status != MessageStatus::Error && !m.content.trim().is_empty()
}

/// Build the model input for `path` (root to leaf).
///
/// - The system prompt comes first (omitted when it is blank).
/// - A condensation applies when its `last_message_id` is on the path; if
///   several apply, the one that sits deepest wins (ties: newest id). Every
///   message up to and including that one is replaced by a single system
///   message holding the summary. Condensations ending off this path are
///   ignored.
/// - Error and empty messages are skipped (see `is_sendable`).
pub fn assemble(
    path: &[Message],
    condensations: &[Condensation],
    system_prompt: &str,
) -> Vec<ChatMessage> {
    let mut out = Vec::with_capacity(path.len() + 2);
    if !system_prompt.trim().is_empty() {
        out.push(ChatMessage::new(Role::System, system_prompt));
    }

    let best = condensations
        .iter()
        .filter_map(|c| {
            path.iter()
                .position(|m| m.id == c.last_message_id)
                .map(|pos| (pos, c))
        })
        .max_by_key(|(pos, c)| (*pos, c.id));

    let start = match best {
        Some((pos, c)) => {
            out.push(ChatMessage::new(
                Role::System,
                format!("{SUMMARY_PREFIX}{}", c.summary),
            ));
            pos + 1
        }
        None => 0,
    };

    out.extend(
        path[start..]
            .iter()
            .filter(|m| is_sendable(m))
            .map(|m| ChatMessage::new(m.role, m.content.clone())),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::{ConversationId, MessageId};

    fn msg(id: i64, role: Role, text: &str) -> Message {
        Message {
            id: MessageId(id),
            conversation_id: ConversationId(1),
            parent_id: None,
            role,
            content: text.into(),
            status: MessageStatus::Complete,
            model_id: None,
            token_count: None,
            created_at: id,
        }
    }

    fn cond(id: i64, last: i64, summary: &str) -> Condensation {
        Condensation {
            id,
            conversation_id: ConversationId(1),
            first_message_id: MessageId(1),
            last_message_id: MessageId(last),
            summary: summary.into(),
            token_count: 1,
            created_at: id,
        }
    }

    fn five() -> Vec<Message> {
        vec![
            msg(1, Role::User, "u1"),
            msg(2, Role::Assistant, "a1"),
            msg(3, Role::User, "u2"),
            msg(4, Role::Assistant, "a2"),
            msg(5, Role::User, "u3"),
        ]
    }

    fn texts(v: &[ChatMessage]) -> Vec<(Role, &str)> {
        v.iter().map(|m| (m.role, m.content.as_str())).collect()
    }

    #[test]
    fn assemble_puts_system_prompt_first() {
        let out = assemble(&five(), &[], "Be kind.");
        assert_eq!(out.len(), 6);
        assert_eq!(out[0], ChatMessage::new(Role::System, "Be kind."));
        assert_eq!(out[1].content, "u1");
        // a blank system prompt adds nothing
        assert_eq!(assemble(&five(), &[], "  ").len(), 5);
    }

    #[test]
    fn assemble_replaces_condensed_range_with_summary() {
        let out = assemble(&five(), &[cond(1, 2, "they said hi")], "sys");
        assert_eq!(
            texts(&out),
            vec![
                (Role::System, "sys"),
                (
                    Role::System,
                    "Summary of the earlier conversation:\nthey said hi"
                ),
                (Role::User, "u2"),
                (Role::Assistant, "a2"),
                (Role::User, "u3"),
            ]
        );
    }

    #[test]
    fn assemble_uses_latest_condensation_on_the_path() {
        let cs = [cond(1, 2, "old"), cond(2, 4, "newer")];
        let out = assemble(&five(), &cs, "sys");
        assert_eq!(
            texts(&out),
            vec![
                (Role::System, "sys"),
                (Role::System, "Summary of the earlier conversation:\nnewer"),
                (Role::User, "u3"),
            ]
        );
        // deepest wins regardless of list order
        let rev = [cond(2, 4, "newer"), cond(1, 2, "old")];
        assert_eq!(assemble(&five(), &rev, "sys"), out);
    }

    #[test]
    fn assemble_ignores_condensation_from_another_branch() {
        let out = assemble(&five(), &[cond(1, 99, "elsewhere")], "sys");
        assert_eq!(out.len(), 6);
        assert!(out.iter().all(|m| !m.content.contains("Summary")));
    }

    #[test]
    fn assemble_skips_error_and_empty_messages() {
        let mut p = five();
        p[1].status = MessageStatus::Error;
        p[1].content = "boom".into();
        p[3].status = MessageStatus::Interrupted;
        p[3].content = String::new();
        let out = assemble(&p, &[], "sys");
        assert_eq!(
            texts(&out),
            vec![
                (Role::System, "sys"),
                (Role::User, "u1"),
                (Role::User, "u2"),
                (Role::User, "u3"),
            ]
        );
    }

    #[test]
    fn assemble_keeps_interrupted_message_with_partial_text() {
        let mut p = five();
        p[3].status = MessageStatus::Interrupted;
        p[3].content = "half an ans".into();
        let out = assemble(&p, &[], "");
        assert!(out.iter().any(|m| m.content == "half an ans"));
    }
}
