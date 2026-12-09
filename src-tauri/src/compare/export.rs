//! Comparisons in an export: one `comparisons.json` or `comparisons.md` file
//! next to the exported pages. Only comparisons that were voted on are
//! written: the file names the models, and a comparison that was never voted
//! on must not give them away.

use crate::chat::export::ExportFormat;
use crate::error::Result;
use crate::store::Store;
use crate::store::compare::{self, Session, Verdict};
use serde::Serialize;

/// One comparison as the JSON file holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedComparison {
    pub prompt: String,
    pub answer_a: String,
    pub answer_b: String,
    pub name_a: String,
    pub name_b: String,
    pub verdict: Verdict,
    /// Milliseconds since 1970 (UTC).
    pub voted_at: i64,
}

/// The file's name inside the export folder.
pub fn file_name(format: ExportFormat) -> String {
    format!("comparisons.{}", format.extension())
}

/// Every voted comparison, oldest vote first.
pub fn voted(store: &Store) -> Result<Vec<ExportedComparison>> {
    let mut out: Vec<(i64, ExportedComparison)> = compare::list_sessions(store)?
        .into_iter()
        .filter_map(|s: Session| {
            let (verdict, voted_at) = (s.vote?, s.voted_at?);
            Some((
                s.id.0,
                ExportedComparison {
                    prompt: s.prompt,
                    answer_a: s.answer_a,
                    answer_b: s.answer_b,
                    name_a: s.name_a,
                    name_b: s.name_b,
                    verdict,
                    voted_at,
                },
            ))
        })
        .collect();
    out.sort_by_key(|(id, c)| (c.voted_at, *id));
    Ok(out.into_iter().map(|(_, c)| c).collect())
}

/// The text of the comparisons file, or `None` when no comparison was voted on.
pub fn render(store: &Store, format: ExportFormat) -> Result<Option<String>> {
    let all = voted(store)?;
    if all.is_empty() {
        return Ok(None);
    }
    Ok(Some(match format {
        ExportFormat::Json => serde_json::to_string_pretty(&all)?,
        ExportFormat::Markdown => markdown(&all),
    }))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `YYYY-MM-DD` (UTC) of a millisecond timestamp.
fn date(ms: i64) -> String {
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn pick_line(c: &ExportedComparison) -> String {
    match c.verdict {
        Verdict::A => format!("Answer A ({}) was better.", one_line(&c.name_a)),
        Verdict::B => format!("Answer B ({}) was better.", one_line(&c.name_b)),
        Verdict::Tie => "The two answers were equally good.".to_string(),
        Verdict::BothBad => "Neither answer was good.".to_string(),
    }
}

fn markdown(all: &[ExportedComparison]) -> String {
    let mut out = String::from("# Comparisons\n");
    for c in all {
        let title: String = one_line(&c.prompt).chars().take(80).collect();
        out.push_str(&format!(
            "\n## {title}\n\n*Picked on {}*\n",
            date(c.voted_at)
        ));
        out.push_str(&format!("\n**Prompt**\n\n{}\n", c.prompt.trim_end()));
        out.push_str(&format!(
            "\n**Answer A ({})**\n\n{}\n",
            one_line(&c.name_a),
            c.answer_a.trim_end()
        ));
        out.push_str(&format!(
            "\n**Answer B ({})**\n\n{}\n",
            one_line(&c.name_b),
            c.answer_b.trim_end()
        ));
        out.push_str(&format!("\n**Your pick:** {}\n", pick_line(c)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::compare::{Side, SideStatus, cast_vote, create_session, set_side};
    use crate::store::testutil::fresh;

    fn session(s: &Store, prompt: &str, a: &str, b: &str, vote: Option<Verdict>) {
        let id = create_session(s, prompt, (1, "Zebra-9B"), (2, "Quokka-4B")).unwrap();
        set_side(s, id, Side::A, SideStatus::Done, Some(a)).unwrap();
        set_side(s, id, Side::B, SideStatus::Done, Some(b)).unwrap();
        if let Some(v) = vote {
            cast_vote(s, id, v).unwrap();
        }
    }

    #[test]
    fn nothing_voted_means_no_file_text() {
        let (_d, _k, s) = fresh();
        assert_eq!(render(&s, ExportFormat::Json).unwrap(), None);
        session(&s, "never picked", "x", "y", None);
        assert_eq!(render(&s, ExportFormat::Json).unwrap(), None);
        assert_eq!(render(&s, ExportFormat::Markdown).unwrap(), None);
    }

    #[test]
    fn json_is_an_array_of_voted_comparisons_only() {
        let (_d, _k, s) = fresh();
        session(&s, "first?", "one a", "one b", Some(Verdict::BothBad));
        session(&s, "hidden?", "secret a", "secret b", None);
        session(&s, "second?", "two a", "two b", Some(Verdict::A));
        let text = render(&s, ExportFormat::Json).unwrap().unwrap();
        assert!(!text.contains("hidden?") && !text.contains("secret"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let list = v.as_array().unwrap();
        assert_eq!(list.len(), 2);
        let first = &list[0];
        assert_eq!(first["prompt"], "first?");
        assert_eq!(first["answerA"], "one a");
        assert_eq!(first["answerB"], "one b");
        assert_eq!(first["nameA"], "Zebra-9B");
        assert_eq!(first["nameB"], "Quokka-4B");
        assert_eq!(first["verdict"], "both_bad");
        assert!(first["votedAt"].as_i64().unwrap() > 0);
        assert_eq!(list[1]["verdict"], "a");
        let mut keys: Vec<&String> = first.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "answerA", "answerB", "nameA", "nameB", "prompt", "verdict", "votedAt"
            ]
        );
    }

    #[test]
    fn markdown_is_readable_sections() {
        let (_d, _k, s) = fresh();
        session(
            &s,
            "Why is the\nsky blue?",
            "Light scatters.",
            "Air.",
            Some(Verdict::B),
        );
        session(&s, "hidden?", "secret a", "secret b", None);
        let md = render(&s, ExportFormat::Markdown).unwrap().unwrap();
        assert!(md.starts_with("# Comparisons\n"));
        assert!(md.contains("## Why is the sky blue?\n"));
        assert!(md.contains("Why is the\nsky blue?"));
        assert!(md.contains("**Answer A (Zebra-9B)**\n\nLight scatters."));
        assert!(md.contains("**Answer B (Quokka-4B)**\n\nAir."));
        assert!(md.contains("**Your pick:** Answer B (Quokka-4B) was better."));
        assert!(!md.contains("hidden?") && !md.contains("secret"));
        assert!(md.contains("*Picked on 20"));
    }

    #[test]
    fn dates_are_civil_utc() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400_000), "2000-02-29");
        assert_eq!(date(1_796_774_399_999), "2026-12-08");
        assert_eq!(date(1_796_774_400_000), "2026-12-09");
        assert_eq!(date(-1), "1969-12-31");
    }
}
