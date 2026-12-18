//! Turning a branch of the conversation into the messages sent to the model.

use crate::chat::attachments::{Files, with_files};
use crate::engine::{ChatMessage, ImagePart};
use crate::store::conversations::{Condensation, Message, MessageId, MessageStatus, Role, Source};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// Exact lead-in for a condensation summary (spec section 6.3).
pub const SUMMARY_PREFIX: &str = "Summary of the earlier conversation:\n";

/// Lead-in for the folder excerpts sent with a message.
pub const EXCERPTS_LEAD: &str = "Excerpts from the project's folder that may help:";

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

/// `is_sendable`, also keeping a message that has a picture and no text.
pub(crate) fn is_sendable_with(m: &Message, files: &Files) -> bool {
    is_sendable(m)
        || (m.marker.is_none()
            && !matches!(m.status, MessageStatus::Error | MessageStatus::Streaming)
            && files
                .get(&m.id)
                .is_some_and(|fs| fs.iter().any(|a| a.picture.is_some())))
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
    excerpts: Option<(MessageId, &[Source])>,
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
    for m in path[start..].iter().filter(|m| is_sendable_with(m, files)) {
        let attached = files.get(&m.id).map(Vec::as_slice).unwrap_or_default();
        let content = with_files(&m.content, attached);
        let images: Vec<ImagePart> = attached
            .iter()
            .filter_map(|a| {
                let p = a.picture.as_ref()?;
                Some(ImagePart {
                    name: a.filename.clone(),
                    jpeg_base64: STANDARD.encode(&p.jpeg),
                    tokens: p.tokens,
                })
            })
            .collect();
        let content = match excerpts {
            Some((id, sources)) if id == m.id => with_excerpts(&content, sources),
            _ => content,
        };
        let len = out.len();
        match out.last_mut() {
            Some(last) if len > first_turn && last.role == m.role => {
                last.content.push_str("\n\n");
                last.content.push_str(&content);
                last.images.extend(images);
            }
            _ => {
                let mut msg = ChatMessage::new(m.role, content);
                msg.images = images;
                out.push(msg);
            }
        }
    }
    out
}

/// `rel_path` with the characters that would break the `<excerpt>` block's
/// attribute escaped.
fn escape_attr(rel_path: &str) -> String {
    rel_path
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// `text` with the excerpts before it: `EXCERPTS_LEAD`, a blank line, then one
/// block per source `<excerpt file="{rel_path}" line="{start_line}">\n{text}\n</excerpt>`
/// separated by blank lines, then a blank line and `text`. Empty sources:
/// `text` unchanged.
pub fn with_excerpts(text: &str, sources: &[Source]) -> String {
    if sources.is_empty() {
        return text.to_string();
    }
    let blocks: Vec<String> = sources
        .iter()
        .map(|s| {
            format!(
                "<excerpt file=\"{}\" line=\"{}\">\n{}\n</excerpt>",
                escape_attr(&s.rel_path),
                s.start_line,
                s.text
            )
        })
        .collect();
    format!("{EXCERPTS_LEAD}\n\n{}\n\n{text}", blocks.join("\n\n"))
}

/// Keeps sources in order while their total `text` length in chars stays within
/// `budget_chars`; a source that would pass it is cut to fit only if at least
/// 400 chars remain (cut at a char boundary, "…" appended), then it stops.
pub fn fit_excerpts(sources: &[Source], budget_chars: usize) -> Vec<Source> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for s in sources {
        let len = s.text.chars().count();
        if used.saturating_add(len) <= budget_chars {
            out.push(s.clone());
            used += len;
            continue;
        }
        let remaining = budget_chars.saturating_sub(used);
        if remaining >= 400 {
            let keep = remaining - 1;
            let mut text: String = s.text.chars().take(keep).collect();
            text.push('…');
            out.push(Source {
                rel_path: s.rel_path.clone(),
                start_line: s.start_line,
                text,
            });
        }
        break;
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
            tool_uses: Vec::new(),
        }
    }

    #[test]
    fn a_reply_s_thinking_is_never_sent_to_the_model() {
        let mut path = five();
        path[1].reasoning = Some("secret thoughts".into());
        let out = assemble(&path, &[], "sys", &Files::new(), None);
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
        let out = assemble(&path, &[], "sys", &Files::new(), None);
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
        let plain = assemble(&path, &[], "", &Files::new(), None);
        assert_eq!(plain.len(), 5);
        assert!(plain.iter().all(|m| m.role != Role::System));
        // Two user turns either side of a marker stay merged as before.
        let around = vec![
            msg(1, Role::User, "a"),
            marker_row(2),
            msg(3, Role::User, "b"),
        ];
        assert_eq!(
            texts(&assemble(&around, &[], "", &Files::new(), None)),
            vec![(Role::User, "a\n\nb")]
        );
    }

    #[test]
    fn assemble_puts_system_prompt_first() {
        let out = assemble(&five(), &[], "Be kind.", &Files::new(), None);
        assert_eq!(out[0], ChatMessage::new(Role::System, "Be kind."));
        assert_eq!(out[1].content, "u1");
        // a blank system prompt adds nothing; roles already alternate
        let plain = assemble(&five(), &[], "  ", &Files::new(), None);
        assert_eq!(plain.len(), 5);
        assert_eq!(plain[0].role, Role::User);
    }

    #[test]
    fn assemble_replaces_condensed_range_with_summary() {
        let out = assemble(
            &five(),
            &[cond(1, 2, "they said hi")],
            "sys",
            &Files::new(),
            None,
        );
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
        let out = assemble(&five(), &[cond(1, 2, "s")], "", &Files::new(), None);
        assert_eq!(
            out[0],
            ChatMessage::new(Role::System, "Summary of the earlier conversation:\ns")
        );
        assert_eq!(out.iter().filter(|m| m.role == Role::System).count(), 1);
    }

    #[test]
    fn blank_summary_adds_no_prefix_message() {
        let out = assemble(&five(), &[cond(1, 2, "  \n")], "sys", &Files::new(), None);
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
        let out = assemble(&five(), &[cond(1, 3, "s")], "sys", &Files::new(), None);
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
        let out = assemble(&five(), &cs, "sys", &Files::new(), None);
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
        assert_eq!(assemble(&five(), &rev, "sys", &Files::new(), None), out);
    }

    #[test]
    fn assemble_ignores_condensation_from_another_branch() {
        let out = assemble(
            &five(),
            &[cond(1, 99, "elsewhere")],
            "sys",
            &Files::new(),
            None,
        );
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
        let out = assemble(&p, &[], "sys", &Files::new(), None);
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
        let out = assemble(&p[..3], &[], "", &Files::new(), None);
        assert_eq!(texts(&out), vec![(Role::User, "u1\n\nu2")]);
    }

    #[test]
    fn streaming_message_is_never_sent_back() {
        let mut p = five();
        p[4] = msg(5, Role::Assistant, "partial so far");
        p[4].status = MessageStatus::Streaming;
        let out = assemble(&p, &[], "", &Files::new(), None);
        assert!(out.iter().all(|m| m.content != "partial so far"));
    }

    #[test]
    fn assemble_keeps_interrupted_message_with_partial_text() {
        let mut p = five();
        p[3].status = MessageStatus::Interrupted;
        p[3].content = "half an ans".into();
        let out = assemble(&p, &[], "", &Files::new(), None);
        assert!(out.iter().any(|m| m.content == "half an ans"));
    }

    fn file(id: i64, message: i64, name: &str, text: &str) -> Attachment {
        Attachment {
            id,
            message_id: MessageId(message),
            filename: name.into(),
            extracted_text: text.into(),
            byte_size: text.len() as u32,
            picture: None,
        }
    }

    fn picture(id: i64, message: i64, name: &str, jpeg: &[u8], tokens: u32) -> Attachment {
        Attachment {
            id,
            message_id: MessageId(message),
            filename: name.into(),
            extracted_text: String::new(),
            byte_size: jpeg.len() as u32,
            picture: Some(crate::store::conversations::Picture {
                jpeg: jpeg.to_vec(),
                tokens,
                width: 4,
                height: 4,
            }),
        }
    }

    #[test]
    fn files_come_before_the_typed_text_in_a_block() {
        let mut files = Files::new();
        files.insert(MessageId(5), vec![file(1, 5, "a.txt", "alpha")]);
        let out = assemble(&five(), &[], "", &files, None);
        assert_eq!(
            out.last().unwrap().content,
            "<file name=\"a.txt\">\nalpha\n</file>\n\nu3"
        );
    }

    #[test]
    fn a_text_file_and_a_picture_keep_their_own_places() {
        let mut files = Files::new();
        files.insert(
            MessageId(5),
            vec![
                file(1, 5, "a.txt", "alpha"),
                picture(2, 5, "shot.png", &[1, 2, 3], 42),
            ],
        );
        let out = assemble(&five(), &[], "", &files, None);
        let last = out.last().unwrap();
        assert_eq!(last.content, "<file name=\"a.txt\">\nalpha\n</file>\n\nu3");
        assert_eq!(last.images.len(), 1);
        assert_eq!(last.images[0].name, "shot.png");
        assert_eq!(last.images[0].tokens, 42);
        assert_eq!(last.images[0].jpeg_base64, STANDARD.encode([1, 2, 3]));
    }

    #[test]
    fn merged_user_messages_keep_both_pictures_in_order() {
        let mut p = five();
        p[1].status = MessageStatus::Error;
        let mut files = Files::new();
        files.insert(MessageId(1), vec![picture(1, 1, "a.png", &[1], 3)]);
        files.insert(MessageId(3), vec![picture(2, 3, "b.png", &[2], 4)]);
        let out = assemble(&p[..3], &[], "", &files, None);
        assert_eq!(texts(&out), vec![(Role::User, "u1\n\nu2")]);
        let names: Vec<&str> = out[0].images.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["a.png", "b.png"]);
        let tokens: Vec<u32> = out[0].images.iter().map(|i| i.tokens).collect();
        assert_eq!(tokens, [3, 4]);
    }

    #[test]
    fn files_of_earlier_messages_are_still_sent() {
        let mut files = Files::new();
        files.insert(
            MessageId(3),
            vec![file(1, 3, "a.txt", "alpha"), file(2, 3, "b.csv", "x,y")],
        );
        let out = assemble(&five(), &[], "sys", &files, None);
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
        let out = assemble(&p[..3], &[], "", &files, None);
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
        let out = assemble(&five(), &[cond(1, 2, "s")], "sys", &files, None);
        assert!(out.iter().all(|m| !m.content.contains("alpha")));
    }

    fn src(rel: &str, line: u32, text: &str) -> Source {
        Source {
            rel_path: rel.into(),
            start_line: line,
            text: text.into(),
        }
    }

    #[test]
    fn with_excerpts_puts_the_blocks_before_the_question() {
        let sources = vec![src("a.txt", 3, "alpha"), src("dir/b <c>.txt", 7, "beta")];
        let out = with_excerpts("question", &sources);
        assert_eq!(
            out,
            "Excerpts from the project's folder that may help:\n\n\
             <excerpt file=\"a.txt\" line=\"3\">\nalpha\n</excerpt>\n\n\
             <excerpt file=\"dir/b &lt;c&gt;.txt\" line=\"7\">\nbeta\n</excerpt>\n\n\
             question"
        );
        // & and " are escaped too, in the attribute only.
        let quoted = with_excerpts("q", &[src("a\"&.txt", 1, "x<y")]);
        assert!(quoted.contains("file=\"a&quot;&amp;.txt\""));
        assert!(quoted.contains("\nx<y\n"));
        // Empty sources leave the text alone.
        assert_eq!(with_excerpts("just this", &[]), "just this");
    }

    #[test]
    fn assemble_applies_excerpts_to_the_named_user_message() {
        let mut path = five();
        path[4].content = "u3".into();
        let sources = vec![src("notes.md", 2, "the excerpt")];
        let out = assemble(
            &path,
            &[],
            "",
            &Files::new(),
            Some((MessageId(5), &sources)),
        );
        assert!(out.last().unwrap().content.starts_with(EXCERPTS_LEAD));
        assert!(out.last().unwrap().content.contains("the excerpt"));
        assert!(out.last().unwrap().content.ends_with("\n\nu3"));
        // Other messages and other ids are untouched.
        assert_eq!(out[0].content, "u1");
        let plain = assemble(
            &path,
            &[],
            "",
            &Files::new(),
            Some((MessageId(99), &sources)),
        );
        assert!(plain.iter().all(|m| !m.content.contains(EXCERPTS_LEAD)));
    }

    #[test]
    fn fit_excerpts_stays_within_the_budget_and_cuts_the_last() {
        let a = src("a", 1, &"x".repeat(500));
        let b = src("b", 1, &"y".repeat(500));
        // Both fit.
        let both = fit_excerpts(&[a.clone(), b.clone()], 1000);
        assert_eq!(both.len(), 2);
        // The second would pass; 400 chars remain, so it is cut with "…".
        let cut = fit_excerpts(&[a.clone(), b.clone()], 900);
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[1].rel_path, "b");
        assert_eq!(cut[1].text.chars().count(), 400);
        assert!(cut[1].text.ends_with('…'));
        assert!(cut[1].text.starts_with('y'));
        // Fewer than 400 chars left: the source is dropped, not cut.
        let dropped = fit_excerpts(&[a.clone(), b.clone()], 800);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0].rel_path, "a");
        // No sources, and a zero budget, keep nothing.
        assert!(fit_excerpts(&[], 100).is_empty());
        assert!(fit_excerpts(&[a], 0).is_empty());
    }
}
