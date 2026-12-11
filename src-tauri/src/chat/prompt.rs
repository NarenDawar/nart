//! Turning a branch of the conversation into the messages sent to the model.

use crate::chat::attachments::{Files, with_files};
use crate::engine::ChatMessage;
use crate::store::conversations::{Condensation, Message, MessageStatus, Role};

/// Exact lead-in for a condensation summary (spec section 6.3).
pub const SUMMARY_PREFIX: &str = "Summary of the earlier conversation:\n";

/// Whether a message is worth sending to the model.
///
/// Rule: messages with status `Error` or `Streaming` are dropped (an error
/// holds no real reply; a streaming message is the reply being written right
/// now and must never be sent back), and so is anything whose text is empty or
/// only whitespace. An interrupted or stopped message with partial text is
/// kept, because that is what the user saw. Switch markers are notes for the
/// reader, not part of the conversation, so they are never sent (this also
/// keeps them out of summaries, `KEEP_RECENT` counts and token measures).
pub(crate) fn is_sendable(m: &Message) -> bool {
    m.marker.is_none()
        && !matches!(m.status, MessageStatus::Error | MessageStatus::Streaming)
        && !m.content.trim().is_empty()
}

/// Build the model input for `path` (root to leaf).
///
/// Chat templates (Qwen3 and others) reject a system message that is not
/// first, and strict ones require alternating roles, so:
/// - There is at most ONE system message, first: the system prompt, then, if a
///   condensation applies, a blank line and the summary. Blank parts are left
///   out, and no system message is emitted when both are blank.
/// - A condensation applies when its `last_message_id` is on the path; if
///   several apply, the deepest wins (ties: newest id). Every message up to
///   and including that one is replaced by the summary. Condensations ending
///   off this path are ignored.
/// - Error, streaming and empty messages are skipped (see `is_sendable`).
/// - A user message's files are written into it as `<file name="...">` blocks
///   BEFORE the typed text (`attachments::with_files`), wherever it sits on the
///   path, so a file stays in the model's memory for the whole branch.
/// - Adjacent messages with the same role are merged, joined by a blank line.
///   The first non-system message may be an assistant turn.
pub fn assemble(
    path: &[Message],
    condensations: &[Condensation],
    system_prompt: &str,
    files: &Files,
) -> Vec<ChatMessage> {
    let best = condensations
        .iter()
        .filter_map(|c| {
            path.iter()
                .position(|m| m.id == c.last_message_id)
                .map(|pos| (pos, c))
        })
        .max_by_key(|(pos, c)| (*pos, c.id));

    let mut system = String::new();
    if !system_prompt.trim().is_empty() {
        system.push_str(system_prompt);
    }
    let mut start = 0;
    if let Some((pos, c)) = best {
        start = pos + 1;
        if !c.summary.trim().is_empty() {
            if !system.is_empty() {
                system.push_str("\n\n");
            }
            system.push_str(SUMMARY_PREFIX);
            system.push_str(&c.summary);
        }
    }

    let mut out: Vec<ChatMessage> = Vec::with_capacity(path.len() + 1);
    if !system.is_empty() {
        out.push(ChatMessage::new(Role::System, system));
    }
    let first_turn = out.len();
    for m in path[start..].iter().filter(|m| is_sendable(m)) {
        let content = match files.get(&m.id) {
            Some(f) => with_files(&m.content, f),
            None => m.content.clone(),
        };
        let len = out.len();
        match out.last_mut() {
            Some(last) if len > first_turn && last.role == m.role => {
                last.content.push_str("\n\n");
                last.content.push_str(&content);
            }
            _ => out.push(ChatMessage::new(m.role, content)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::{Attachment, ConversationId, MessageId};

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
            marker: None,
            reasoning: None,
            thought_ms: None,
        }
    }

    #[test]
    fn a_reply_s_thinking_is_never_sent_to_the_model() {
        let mut path = five();
        path[1].reasoning = Some("secret thoughts".into());
        let out = assemble(&path, &[], "sys", &Files::new());
        assert!(out.iter().all(|m| !m.content.contains("secret thoughts")));
        assert_eq!(out[2], ChatMessage::new(Role::Assistant, "a1"));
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

    fn marker_row(id: i64) -> Message {
        let mut m = msg(
            id,
            Role::System,
            crate::store::conversations::MARKER_CONTENT,
        );
        m.marker = Some(r#"{"switch":"model","to":"X","where":"local"}"#.into());
        m
    }

    #[test]
    fn marker_rows_are_skipped_by_assembly() {
        let mut path = five();
        path.insert(2, marker_row(10));
        path.insert(5, marker_row(11));
        assert!(!is_sendable(&path[2]));
        let out = assemble(&path, &[], "sys", &Files::new());
        assert_eq!(
            texts(&out),
            vec![
                (Role::System, "sys"),
                (Role::User, "u1"),
                (Role::Assistant, "a1"),
                (Role::User, "u2"),
                (Role::Assistant, "a2"),
                (Role::User, "u3"),
            ]
        );
        // With no system prompt there is still no system message from a marker.
        let plain = assemble(&path, &[], "", &Files::new());
        assert_eq!(plain.len(), 5);
        assert!(plain.iter().all(|m| m.role != Role::System));
        // Two user turns either side of a marker stay merged as before.
        let around = vec![
            msg(1, Role::User, "a"),
            marker_row(2),
            msg(3, Role::User, "b"),
        ];
        assert_eq!(
            texts(&assemble(&around, &[], "", &Files::new())),
            vec![(Role::User, "a\n\nb")]
        );
    }

    #[test]
    fn assemble_puts_system_prompt_first() {
        let out = assemble(&five(), &[], "Be kind.", &Files::new());
        assert_eq!(out[0], ChatMessage::new(Role::System, "Be kind."));
        assert_eq!(out[1].content, "u1");
        // a blank system prompt adds nothing; roles already alternate
        let plain = assemble(&five(), &[], "  ", &Files::new());
        assert_eq!(plain.len(), 5);
        assert_eq!(plain[0].role, Role::User);
    }

    #[test]
    fn assemble_replaces_condensed_range_with_summary() {
        let out = assemble(&five(), &[cond(1, 2, "they said hi")], "sys", &Files::new());
        assert_eq!(
            texts(&out),
            vec![
                (
                    Role::System,
                    "sys\n\nSummary of the earlier conversation:\nthey said hi"
                ),
                (Role::User, "u2"),
                (Role::Assistant, "a2"),
                (Role::User, "u3"),
            ]
        );
    }

    #[test]
    fn summary_without_system_prompt_is_the_only_system_message() {
        let out = assemble(&five(), &[cond(1, 2, "s")], "", &Files::new());
        assert_eq!(
            out[0],
            ChatMessage::new(Role::System, "Summary of the earlier conversation:\ns")
        );
        assert_eq!(out.iter().filter(|m| m.role == Role::System).count(), 1);
    }

    #[test]
    fn blank_summary_adds_no_prefix_message() {
        let out = assemble(&five(), &[cond(1, 2, "  \n")], "sys", &Files::new());
        assert_eq!(
            texts(&out),
            vec![
                (Role::System, "sys"),
                (Role::User, "u2"),
                (Role::Assistant, "a2"),
                (Role::User, "u3"),
            ]
        );
    }

    #[test]
    fn summary_followed_by_assistant_turn_is_allowed() {
        let out = assemble(&five(), &[cond(1, 3, "s")], "sys", &Files::new());
        assert_eq!(
            texts(&out),
            vec![
                (
                    Role::System,
                    "sys\n\nSummary of the earlier conversation:\ns"
                ),
                (Role::Assistant, "a2"),
                (Role::User, "u3"),
            ]
        );
    }

    #[test]
    fn assemble_uses_latest_condensation_on_the_path() {
        let cs = [cond(1, 2, "old"), cond(2, 4, "newer")];
        let out = assemble(&five(), &cs, "sys", &Files::new());
        assert_eq!(
            texts(&out),
            vec![
                (
                    Role::System,
                    "sys\n\nSummary of the earlier conversation:\nnewer"
                ),
                (Role::User, "u3"),
            ]
        );
        // deepest wins regardless of list order
        let rev = [cond(2, 4, "newer"), cond(1, 2, "old")];
        assert_eq!(assemble(&five(), &rev, "sys", &Files::new()), out);
    }

    #[test]
    fn assemble_ignores_condensation_from_another_branch() {
        let out = assemble(&five(), &[cond(1, 99, "elsewhere")], "sys", &Files::new());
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
        let out = assemble(&p, &[], "sys", &Files::new());
        // u1, u2, u3 are adjacent user turns once the replies are skipped
        assert_eq!(
            texts(&out),
            vec![(Role::System, "sys"), (Role::User, "u1\n\nu2\n\nu3")]
        );
    }

    #[test]
    fn errored_assistant_between_users_merges_two_user_turns() {
        let mut p = five();
        p[1].status = MessageStatus::Error;
        let out = assemble(&p[..3], &[], "", &Files::new());
        assert_eq!(texts(&out), vec![(Role::User, "u1\n\nu2")]);
    }

    #[test]
    fn streaming_message_is_never_sent_back() {
        let mut p = five();
        p[4] = msg(5, Role::Assistant, "partial so far");
        p[4].status = MessageStatus::Streaming;
        let out = assemble(&p, &[], "", &Files::new());
        assert!(out.iter().all(|m| m.content != "partial so far"));
    }

    #[test]
    fn assemble_keeps_interrupted_message_with_partial_text() {
        let mut p = five();
        p[3].status = MessageStatus::Interrupted;
        p[3].content = "half an ans".into();
        let out = assemble(&p, &[], "", &Files::new());
        assert!(out.iter().any(|m| m.content == "half an ans"));
    }

    fn file(id: i64, message: i64, name: &str, text: &str) -> Attachment {
        Attachment {
            id,
            message_id: MessageId(message),
            filename: name.into(),
            extracted_text: text.into(),
            byte_size: text.len() as u32,
        }
    }

    #[test]
    fn files_come_before_the_typed_text_in_a_block() {
        let mut files = Files::new();
        files.insert(MessageId(5), vec![file(1, 5, "a.txt", "alpha")]);
        let out = assemble(&five(), &[], "", &files);
        assert_eq!(
            out.last().unwrap().content,
            "<file name=\"a.txt\">\nalpha\n</file>\n\nu3"
        );
    }

    #[test]
    fn files_of_earlier_messages_are_still_sent() {
        let mut files = Files::new();
        files.insert(
            MessageId(3),
            vec![file(1, 3, "a.txt", "alpha"), file(2, 3, "b.csv", "x,y")],
        );
        let out = assemble(&five(), &[], "sys", &files);
        assert_eq!(
            texts(&out)[3],
            (
                Role::User,
                "<file name=\"a.txt\">\nalpha\n</file>\n\n<file name=\"b.csv\">\nx,y\n</file>\n\nu2"
            )
        );
        // other turns are untouched
        assert_eq!(out[1].content, "u1");
    }

    #[test]
    fn files_survive_merging_of_adjacent_user_turns() {
        let mut p = five();
        p[1].status = MessageStatus::Error;
        let mut files = Files::new();
        files.insert(MessageId(3), vec![file(1, 3, "a.txt", "alpha")]);
        let out = assemble(&p[..3], &[], "", &files);
        assert_eq!(
            texts(&out),
            vec![(
                Role::User,
                "u1\n\n<file name=\"a.txt\">\nalpha\n</file>\n\nu2"
            )]
        );
    }

    #[test]
    fn a_condensed_message_takes_its_files_with_it() {
        let mut files = Files::new();
        files.insert(MessageId(1), vec![file(1, 1, "a.txt", "alpha")]);
        let out = assemble(&five(), &[cond(1, 2, "s")], "sys", &files);
        assert!(out.iter().all(|m| !m.content.contains("alpha")));
    }
}
