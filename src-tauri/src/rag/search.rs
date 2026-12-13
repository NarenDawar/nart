//! Keyword search in one project's index, through FTS5.

use crate::error::Result;
use crate::store::Store;
use crate::store::projects::ProjectId;
use rusqlite::params;

/// Words too common to narrow a search.
pub const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "on", "for", "is", "are", "was", "it", "this",
    "that", "what", "how", "why", "with", "my", "i", "you", "do", "does", "can",
];

/// Most words one query may use.
pub const MAX_WORDS: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub chunk_id: i64,
    pub rel_path: String,
    pub start_line: u32,
    pub text: String,
    /// `-bm25`: higher is a better match.
    pub score: f64,
}

/// The FTS query for `query`: lowercase words of two or more letters or
/// digits, stopwords dropped, each quoted and joined with `OR`.
fn fts_query(query: &str) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    for word in query.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.chars().count() < 2 {
            continue;
        }
        if STOPWORDS.contains(&word.as_str()) {
            continue;
        }
        if words.iter().any(|w| w == &word) {
            continue;
        }
        words.push(word);
        if words.len() == MAX_WORDS {
            break;
        }
    }
    if words.is_empty() {
        return None;
    }
    Some(
        words
            .iter()
            .map(|w| format!("\"{w}\""))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

/// Keyword search within one project. Lower `bm25` is better; `score` is its
/// negation.
pub fn keyword(store: &Store, project: ProjectId, query: &str, limit: usize) -> Result<Vec<Hit>> {
    let Some(match_query) = fts_query(query) else {
        return Ok(Vec::new());
    };
    if limit == 0 {
        return Ok(Vec::new());
    }
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT c.id, f.rel_path, c.start_line, c.text, -bm25(chunks_fts) AS score
           FROM chunks_fts
           JOIN chunks c ON c.id = chunks_fts.rowid
           JOIN project_files f ON f.id = c.file_id
          WHERE chunks_fts MATCH ?1 AND f.project_id = ?2
          ORDER BY bm25(chunks_fts)
          LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![match_query, project.0, limit as i64], |r| {
        Ok(Hit {
            chunk_id: r.get(0)?,
            rel_path: r.get(1)?,
            start_line: r.get::<_, i64>(2)?.max(0) as u32,
            text: r.get(3)?,
            score: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rag::index;
    use crate::store::projects;
    use crate::store::testutil::fresh;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    fn index_folder(root: &Path) -> (tempfile::TempDir, crate::store::Store, ProjectId) {
        let (d, _k, store) = fresh();
        let p = projects::create(&store, "P").unwrap();
        projects::set_folder(&store, p.id, Some(root.to_str().unwrap())).unwrap();
        index::update(&store, p.id, &|_| {}, &AtomicBool::new(false)).unwrap();
        (d, store, p.id)
    }

    fn write(dir: &Path, rel: &str, body: &str) {
        std::fs::write(dir.join(rel), body).unwrap();
    }

    #[test]
    fn finds_a_word_in_one_project_only() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        write(one.path(), "a.txt", "the quokka lives here");
        write(two.path(), "b.txt", "the quokka lives there");
        let (_one_d, store, p1) = index_folder(one.path());
        let p2 = projects::create(&store, "Two").unwrap();
        projects::set_folder(&store, p2.id, Some(two.path().to_str().unwrap())).unwrap();
        index::update(&store, p2.id, &|_| {}, &AtomicBool::new(false)).unwrap();

        let hits = keyword(&store, p1, "quokka", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].rel_path, "a.txt");
        assert!(hits[0].score > 0.0);
        let other = keyword(&store, p2.id, "quokka", 10).unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].rel_path, "b.txt");
    }

    #[test]
    fn a_stopword_only_query_finds_nothing() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "the and of");
        let (_d, store, p) = index_folder(root.path());
        assert!(
            keyword(&store, p, "the and of to in", 10)
                .unwrap()
                .is_empty()
        );
        assert!(keyword(&store, p, "", 10).unwrap().is_empty());
        assert!(keyword(&store, p, "a i", 10).unwrap().is_empty());
    }

    #[test]
    fn quotes_and_symbols_do_not_break_the_fts_query() {
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "say hello to the world");
        let (_d, store, p) = index_folder(root.path());
        assert_eq!(keyword(&store, p, "\"hello\"", 10).unwrap().len(), 1);
        assert_eq!(keyword(&store, p, "\"unclosed OR", 10).unwrap().len(), 0);
        assert_eq!(keyword(&store, p, "hello!!*", 10).unwrap().len(), 1);
    }

    #[test]
    fn the_limit_is_respected() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..5 {
            write(root.path(), &format!("{n}.txt"), "elephant elephant");
        }
        let (_d, store, p) = index_folder(root.path());
        assert_eq!(keyword(&store, p, "elephant", 3).unwrap().len(), 3);
    }
}
