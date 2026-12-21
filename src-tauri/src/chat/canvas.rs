//! The page's canvas: one working document sent as a file and updated from
//! replies. This is the pure part: naming and picking a document out of a
//! reply.

pub const CANVAS_FILE_PREFIX: &str = "Canvas: ";
pub const CANVAS_SYSTEM_LINE: &str = "The person is working on the document in the file named \"Canvas: …\". If they ask for a change to it, reply with the complete updated document in one fenced code block, then at most one short sentence. If they only ask about it, answer normally and do not rewrite it.";
pub const MSG_NO_CANVAS: &str = "This page has no canvas yet.";
pub const MSG_NOTHING_TO_UNDO: &str = "There is nothing to undo.";
pub const MSG_CANVAS_TOO_LONG: &str = "This is too long for the canvas.";
pub const MAX_CANVAS_CHARS: usize = 200_000;

/// The attachment name the canvas travels under.
pub fn file_name(title: &str) -> String {
    format!("{CANVAS_FILE_PREFIX}{title}")
}

/// Whether an attachment name is a canvas.
pub fn is_canvas_file(name: &str) -> bool {
    name.starts_with(CANVAS_FILE_PREFIX)
}

/// The opening fence on `line`, as its character and length, when there is one.
fn opening_fence(line: &str) -> Option<(char, usize)> {
    let rest = line.trim_start();
    let fence = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = rest.chars().take_while(|c| *c == fence).count();
    (len >= 3).then_some((fence, len))
}

/// Whether `line` is a closing fence for a block opened with `fence` repeated
/// at least `min_len` times.
fn closes(line: &str, fence: char, min_len: usize) -> bool {
    let line = line.trim();
    let len = line.chars().count();
    len >= min_len && line.chars().all(|c| c == fence)
}

/// The bodies of every closed fenced block in `reply`, in order.
fn closed_blocks(reply: &str) -> Vec<String> {
    let lines: Vec<&str> = reply.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some((fence, len)) = opening_fence(lines[i]) else {
            i += 1;
            continue;
        };
        if let Some(j) = (i + 1..lines.len()).find(|&j| closes(lines[j], fence, len)) {
            blocks.push(lines[i + 1..j].join("\n"));
            i = j + 1;
        } else {
            i += 1;
        }
    }
    blocks
}

/// The document a reply should put into the canvas: its longest closed fenced
/// block, when the canvas is empty or the block is at least 40% as long as the
/// canvas. `None` otherwise, so a short snippet cannot replace a longer
/// document.
pub fn reply_document(reply: &str, current: &str) -> Option<String> {
    let mut best: Option<String> = None;
    let mut best_len = 0;
    for body in closed_blocks(reply) {
        let len = body.chars().count();
        if best.is_none() || len > best_len {
            best_len = len;
            best = Some(body);
        }
    }
    let body = best?;
    if body.trim().is_empty() {
        return None;
    }
    if !current.trim().is_empty() && body.chars().count() * 10 < current.chars().count() * 4 {
        return None;
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_longest_of_two_closed_blocks() {
        let reply = "Here:\n```\nshort\n```\nthen\n```\na much longer body\n```\n";
        assert_eq!(
            reply_document(reply, "").as_deref(),
            Some("a much longer body")
        );
    }

    #[test]
    fn none_with_no_fence_or_an_unclosed_fence() {
        assert_eq!(reply_document("just an answer", ""), None);
        assert_eq!(reply_document("```\nabc", ""), None);
    }

    #[test]
    fn a_short_block_does_not_replace_a_longer_canvas() {
        let body = "ten chars!";
        assert_eq!(body.chars().count(), 10);
        let long = "x".repeat(100);
        let reply = format!("```\n{body}\n```");
        assert_eq!(reply_document(&reply, &long), None);
        assert_eq!(reply_document(&reply, ""), Some(body.to_string()));
        assert_eq!(reply_document(&reply, "   \n"), Some(body.to_string()));
    }

    #[test]
    fn accepts_tilde_fences_and_info_strings_without_a_trailing_newline() {
        assert_eq!(
            reply_document("~~~py\nprint(1)\n~~~", "").as_deref(),
            Some("print(1)")
        );
        assert_eq!(
            reply_document("```python\nprint(1)\nprint(2)\n```", "").as_deref(),
            Some("print(1)\nprint(2)")
        );
    }

    #[test]
    fn canvas_files_are_known_by_their_prefix() {
        assert!(is_canvas_file("Canvas: x"));
        assert!(!is_canvas_file("canvas.txt"));
    }
}
