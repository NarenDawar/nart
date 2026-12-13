//! Splitting a file's text into overlapping chunks for the keyword index.
//!
//! All lengths are counted in characters, never bytes, so a chunk can never
//! split a multi-byte character. Breaks prefer a paragraph, then a line, then
//! a word, and only use the hard limit for a run with no whitespace at all.

/// Most characters one chunk holds.
pub const CHUNK_CHARS: usize = 1200;
/// How far a chunk starts before the previous chunk ended.
pub const OVERLAP_CHARS: usize = 200;
/// How far a moved start may travel to reach whitespace.
const SEEK_CHARS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// One-based line number where the chunk starts.
    pub start_line: u32,
    pub text: String,
}

/// Splits `text` into chunks of at most `CHUNK_CHARS` characters, each
/// starting `OVERLAP_CHARS` before the previous end (moved forward to
/// whitespace when it is close). Chunks are trimmed and empty ones dropped.
pub fn chunk(text: &str) -> Vec<Chunk> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    if n == 0 {
        return out;
    }

    let mut start = 0;
    let mut counted_to = 0;
    let mut newlines_before = 0u32;

    loop {
        while counted_to < start {
            if chars[counted_to] == '\n' {
                newlines_before += 1;
            }
            counted_to += 1;
        }

        let hard_end = (start + CHUNK_CHARS).min(n);
        let end = if hard_end == n {
            n
        } else {
            choose_break(&chars, start, hard_end)
        };

        let piece: String = chars[start..end].iter().collect();
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            out.push(Chunk {
                start_line: newlines_before + 1,
                text: trimmed.to_string(),
            });
        }

        if end >= n {
            break;
        }

        let mut next = end.saturating_sub(OVERLAP_CHARS);
        if next <= start {
            next = start + 1;
        }
        let stop = (next + SEEK_CHARS).min(n);
        let mut at = next;
        while at < stop && !chars[at].is_whitespace() {
            at += 1;
        }
        if at < stop {
            next = at;
        }
        if next <= start {
            next = start + 1;
        }
        start = next;
    }
    out
}

/// Where the chunk ending at `hard_end` should stop instead.
fn choose_break(chars: &[char], start: usize, hard_end: usize) -> usize {
    let half = start + (hard_end - start) / 2;

    // The last blank line that sits in the second half of the window.
    let mut i = hard_end;
    while i > start + 1 {
        if chars[i - 1] == '\n' && chars[i - 2] == '\n' && i - 2 >= half {
            return i;
        }
        i -= 1;
    }

    // The last line break, then the last space, in the second half too: an
    // early break would make a chunk shorter than the overlap.
    for stop in ['\n', ' '] {
        let mut i = hard_end;
        while i > half {
            if chars[i - 1] == stop {
                return i;
            }
            i -= 1;
        }
    }

    hard_end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_early_line_break_does_not_make_tiny_chunks() {
        let text = format!("a\n{}", "x".repeat(3000));
        let c = chunk(&text);
        assert!(c.len() <= 4, "{} chunks", c.len());
        assert!(c.iter().all(|k| k.text.chars().count() <= CHUNK_CHARS));
    }

    #[test]
    fn short_text_is_one_chunk() {
        let c = chunk("hello world");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].start_line, 1);
        assert_eq!(c[0].text, "hello world");
        assert!(chunk("").is_empty());
    }

    #[test]
    fn long_text_chunks_are_within_the_limit_and_overlap() {
        let words = "alpha bravo charlie delta echo ".repeat(300);
        let c = chunk(&words);
        assert!(c.len() > 1);
        for chunk in &c {
            assert!(chunk.text.chars().count() <= CHUNK_CHARS);
        }
        for pair in c.windows(2) {
            let prev: Vec<char> = pair[0].text.chars().collect();
            let tail: String = prev[prev.len().saturating_sub(50)..].iter().collect();
            assert!(
                pair[1].text.contains(&tail),
                "chunks do not overlap: {:?} / {:?}",
                &pair[0].text,
                &pair[1].text
            );
        }
    }

    #[test]
    fn start_line_follows_the_newlines_before_the_chunk() {
        let text = (1..=400)
            .map(|n| format!("line {n} padding padding padding\n"))
            .collect::<String>();
        let c = chunk(&text);
        assert_eq!(c[0].start_line, 1);
        assert!(c.len() > 1);
        // Every chunk's first visible character is on or just after its
        // recorded line (leading whitespace is trimmed).
        for chunk in &c {
            let needle: String = chunk.text.chars().take(12).collect();
            let byte = text.find(&needle).unwrap();
            let line = 1 + text[..byte].matches('\n').count();
            assert!(
                line == chunk.start_line as usize || line == chunk.start_line as usize + 1,
                "start_line {} but text begins on line {line}",
                chunk.start_line
            );
        }
    }

    #[test]
    fn a_paragraph_break_beats_a_hard_cut() {
        let first = "a".repeat(900);
        let text = format!("{first}\n\n{}", "b".repeat(1000));
        let c = chunk(&text);
        assert!(c.len() > 1);
        assert!(!c[0].text.contains('b'), "{:?}", c[0].text);
        assert!(c[1].text.contains("bbbb"));
    }

    #[test]
    fn a_five_thousand_character_word_still_advances() {
        let text = "x".repeat(5000);
        let c = chunk(&text);
        assert!(c.len() >= 4);
        for chunk in &c {
            assert!(!chunk.text.is_empty());
            assert!(chunk.text.chars().count() <= CHUNK_CHARS);
        }
    }
}
