//! "About you": short facts the person approved, sent with every page.
use super::{Store, settings};
use crate::error::{AppError, Result};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

pub const MAX_FACTS: usize = 25;
pub const MAX_FACT_CHARS: usize = 160;
pub const MAX_TOTAL_CHARS: usize = 1600;
pub const ENABLED: &str = "about_you_enabled"; // settings key, bool, missing = true
pub const MSG_EMPTY: &str = "Write the fact first.";
pub fn msg_too_long() -> String {
    format!("Keep it under {MAX_FACT_CHARS} characters.")
}
pub fn msg_full() -> String {
    format!("You can keep up to {MAX_FACTS} facts. Remove one to add another.")
}
pub const MSG_TOTAL: &str = "That's more than fits with every page. Shorten or remove a fact first.";
pub const MSG_DUPLICATE: &str = "That's already saved.";
pub const MSG_MISSING: &str = "That fact is no longer there.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AboutFact {
    pub id: i64,
    pub text: String,
    pub created_at: i64,
}

pub fn list(store: &Store) -> Result<Vec<AboutFact>> {
    facts_except(store, None)
}

fn facts_except(store: &Store, exclude: Option<i64>) -> Result<Vec<AboutFact>> {
    let conn = store.conn();
    let mut stmt =
        conn.prepare("SELECT id, text, created_at FROM about_facts ORDER BY id ASC")?;
    let rows = stmt.query_map([], |r| {
        Ok(AboutFact {
            id: r.get(0)?,
            text: r.get(1)?,
            created_at: r.get(2)?,
        })
    })?;
    let mut facts: Vec<AboutFact> = rows.collect::<rusqlite::Result<_>>()?;
    if let Some(exclude) = exclude {
        facts.retain(|f| f.id != exclude);
    }
    Ok(facts)
}

/// Refuses a trimmed fact that is empty or too long.
fn check_text(text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(AppError::Invalid(MSG_EMPTY.into()));
    }
    if text.chars().count() > MAX_FACT_CHARS {
        return Err(AppError::Invalid(msg_too_long()));
    }
    Ok(())
}

/// Refuses a fact that repeats one of `others` (ignoring ASCII case) or that
/// makes the total longer than fits with every page.
fn check_others(others: &[AboutFact], text: &str) -> Result<()> {
    if others.iter().any(|f| f.text.eq_ignore_ascii_case(text)) {
        return Err(AppError::Invalid(MSG_DUPLICATE.into()));
    }
    let total: usize = others.iter().map(|f| f.text.chars().count()).sum::<usize>()
        + text.chars().count();
    if total > MAX_TOTAL_CHARS {
        return Err(AppError::Invalid(MSG_TOTAL.into()));
    }
    Ok(())
}

pub fn add(store: &Store, text: &str) -> Result<AboutFact> {
    let text = text.trim();
    check_text(text)?;
    let others = facts_except(store, None)?;
    if others.len() >= MAX_FACTS {
        return Err(AppError::Invalid(msg_full()));
    }
    check_others(&others, text)?;
    let now = crate::store::now_ms() / 1000;
    let conn = store.conn();
    conn.execute(
        "INSERT INTO about_facts (text, created_at) VALUES (?1, ?2)",
        params![text, now],
    )?;
    Ok(AboutFact {
        id: conn.last_insert_rowid(),
        text: text.to_string(),
        created_at: now,
    })
}

pub fn update(store: &Store, id: i64, text: &str) -> Result<AboutFact> {
    let created_at: Option<i64> = store
        .conn()
        .query_row(
            "SELECT created_at FROM about_facts WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(created_at) = created_at else {
        return Err(AppError::Invalid(MSG_MISSING.into()));
    };
    let text = text.trim();
    check_text(text)?;
    let others = facts_except(store, Some(id))?;
    check_others(&others, text)?;
    store.conn().execute(
        "UPDATE about_facts SET text = ?1 WHERE id = ?2",
        params![text, id],
    )?;
    Ok(AboutFact {
        id,
        text: text.to_string(),
        created_at,
    })
}

pub fn delete(store: &Store, id: i64) -> Result<()> {
    store
        .conn()
        .execute("DELETE FROM about_facts WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn enabled(store: &Store) -> bool {
    settings::get::<bool>(store, ENABLED)
        .ok()
        .flatten()
        .unwrap_or(true)
}

pub fn set_enabled(store: &Store, on: bool) -> Result<()> {
    settings::set(store, ENABLED, &on)
}

/// The block appended to a page's system prompt, or None when off or there are no facts.
pub fn prompt_block(store: &Store) -> Option<String> {
    if !enabled(store) {
        return None;
    }
    match list(store) {
        Ok(facts) if !facts.is_empty() => {
            let mut block = String::from(
                "The person you are talking with told you these things about themselves. Use them when they matter; do not bring them up otherwise.",
            );
            for fact in &facts {
                block.push_str("\n- ");
                block.push_str(&fact.text);
            }
            Some(block)
        }
        Ok(_) => None,
        Err(e) => {
            crate::log_error!("about facts could not be read: {e:?}");
            None
        }
    }
}

/// Whether `text` (trimmed, case-insensitive) equals a saved fact.
pub fn is_saved(store: &Store, text: &str) -> Result<bool> {
    let text = text.trim();
    Ok(list(store)?
        .iter()
        .any(|f| f.text.eq_ignore_ascii_case(text)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    fn invalid(e: AppError) -> String {
        match e {
            AppError::Invalid(m) => m,
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn add_list_order_and_trimming() {
        let (_d, _k, s) = fresh();
        let first = add(&s, "  I live in Lisbon.  ").unwrap();
        assert_eq!(first.text, "I live in Lisbon.");
        let second = add(&s, "I like tea.").unwrap();
        let facts = list(&s).unwrap();
        assert_eq!(facts, vec![first, second]);
        assert!(facts[0].id < facts[1].id);
        assert!(facts[0].created_at > 0);
    }

    #[test]
    fn empty_is_refused() {
        let (_d, _k, s) = fresh();
        assert_eq!(invalid(add(&s, "   ").unwrap_err()), MSG_EMPTY);
        assert!(list(&s).unwrap().is_empty());
    }

    #[test]
    fn too_long_is_refused() {
        let (_d, _k, s) = fresh();
        let long = "x".repeat(MAX_FACT_CHARS + 1);
        assert_eq!(invalid(add(&s, &long).unwrap_err()), msg_too_long());
        // Exactly the limit is fine.
        add(&s, &"x".repeat(MAX_FACT_CHARS)).unwrap();
    }

    #[test]
    fn full_is_refused() {
        let (_d, _k, s) = fresh();
        for i in 0..MAX_FACTS {
            add(&s, &format!("fact {i}")).unwrap();
        }
        assert_eq!(invalid(add(&s, "one more").unwrap_err()), msg_full());
        assert_eq!(list(&s).unwrap().len(), MAX_FACTS);
    }

    #[test]
    fn duplicate_ignores_ascii_case() {
        let (_d, _k, s) = fresh();
        add(&s, "Pizza").unwrap();
        assert_eq!(invalid(add(&s, "pizza").unwrap_err()), MSG_DUPLICATE);
        assert_eq!(list(&s).unwrap().len(), 1);
    }

    #[test]
    fn total_is_refused() {
        let (_d, _k, s) = fresh();
        // Ten 160-character facts fill the whole total exactly.
        for i in 0..10 {
            add(&s, &format!("{i}{}", "x".repeat(MAX_FACT_CHARS - 1))).unwrap();
        }
        assert_eq!(invalid(add(&s, "z").unwrap_err()), MSG_TOTAL);
        assert_eq!(list(&s).unwrap().len(), 10);
    }

    #[test]
    fn update_keeps_id_and_refuses_other_facts_text() {
        let (_d, _k, s) = fresh();
        let a = add(&s, "First").unwrap();
        let b = add(&s, "Second").unwrap();
        assert_eq!(
            invalid(update(&s, a.id, "second").unwrap_err()),
            MSG_DUPLICATE
        );
        // Saving its own text (in another case) is allowed.
        let updated = update(&s, a.id, "first").unwrap();
        assert_eq!(updated.id, a.id);
        assert_eq!(updated.created_at, a.created_at);
        assert_eq!(updated.text, "first");
        assert_eq!(list(&s).unwrap(), vec![updated, b]);
    }

    #[test]
    fn update_unknown_id_is_missing() {
        let (_d, _k, s) = fresh();
        assert_eq!(invalid(update(&s, 999, "x").unwrap_err()), MSG_MISSING);
    }

    #[test]
    fn delete_removes_and_unknown_is_fine() {
        let (_d, _k, s) = fresh();
        let a = add(&s, "First").unwrap();
        delete(&s, a.id).unwrap();
        assert!(list(&s).unwrap().is_empty());
        delete(&s, a.id).unwrap();
        delete(&s, 999).unwrap();
    }

    #[test]
    fn enabled_defaults_true_and_follows_the_setting() {
        let (_d, _k, s) = fresh();
        assert!(enabled(&s));
        set_enabled(&s, false).unwrap();
        assert!(!enabled(&s));
        set_enabled(&s, true).unwrap();
        assert!(enabled(&s));
    }

    #[test]
    fn prompt_block_is_none_when_empty_or_disabled() {
        let (_d, _k, s) = fresh();
        assert_eq!(prompt_block(&s), None);
        add(&s, "I live in Lisbon.").unwrap();
        set_enabled(&s, false).unwrap();
        assert_eq!(prompt_block(&s), None);
    }

    #[test]
    fn prompt_block_has_the_exact_shape() {
        let (_d, _k, s) = fresh();
        add(&s, "I live in Lisbon.").unwrap();
        add(&s, "I like tea.").unwrap();
        assert_eq!(
            prompt_block(&s).unwrap(),
            "The person you are talking with told you these things about themselves. Use them when they matter; do not bring them up otherwise.\n- I live in Lisbon.\n- I like tea."
        );
    }

    #[test]
    fn is_saved_ignores_case_and_surrounding_space() {
        let (_d, _k, s) = fresh();
        add(&s, "Pizza").unwrap();
        assert!(is_saved(&s, "pizza").unwrap());
        assert!(is_saved(&s, "  PIZZA  ").unwrap());
        assert!(!is_saved(&s, "sushi").unwrap());
    }
}
