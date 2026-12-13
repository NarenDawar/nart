//! The excerpts sent with a new message: a few pieces of the project's folder
//! that match the question. It never fails a send: any problem gives an empty
//! list and a line in the log.

use super::hybrid;
use super::search::Hit;
use super::search_model;
use super::vectors;
use crate::AppState;
use crate::store::Store;
use crate::store::conversations::Source;
use crate::store::projects::{self, ProjectId};
use tauri::{AppHandle, Manager, Runtime};

/// Most excerpts sent with one message.
pub const MAX_EXCERPTS: usize = 8;

/// The excerpts for `question` from the project's folder. Never fails a send:
/// no project, no folder, an empty index or any error gives an empty Vec
/// (errors go to `crate::log_error!`). Meaning search is used when the search
/// model is installed and the project has vectors: the question is embedded as
/// `QUERY_PREFIX + question` through `AppState.embedder` and prepared with
/// `vectors::prepare`; if that fails, keyword search alone.
pub async fn retrieve<R: Runtime>(
    app: &AppHandle<R>,
    store: &Store,
    project: Option<ProjectId>,
    question: &str,
) -> Vec<Source> {
    let Some(project) = project else {
        return Vec::new();
    };
    let has_folder = match projects::get(store, project) {
        Ok(p) => p.folder.is_some(),
        Err(e) => {
            crate::log_error!("could not read the project for folder search: {e:?}");
            return Vec::new();
        }
    };
    if !has_folder {
        return Vec::new();
    }
    let query_vec = meaning_vec(app, store, project, question).await;
    match hybrid::search(store, project, question, query_vec.as_deref(), MAX_EXCERPTS) {
        Ok(hits) => to_sources(hits),
        Err(e) => {
            crate::log_error!("folder search failed: {e:?}");
            Vec::new()
        }
    }
}

/// The question's meaning vector, when the search model is installed and the
/// project has vectors and the embedding works. `None` means keyword search
/// alone.
async fn meaning_vec<R: Runtime>(
    app: &AppHandle<R>,
    store: &Store,
    project: ProjectId,
    question: &str,
) -> Option<Vec<f32>> {
    let state = app.state::<AppState>();
    let models_dir = match state.models_dir() {
        Ok(d) => d,
        Err(e) => {
            crate::log_error!("could not find the models folder for search: {e:?}");
            return None;
        }
    };
    if !search_model::installed(&models_dir) {
        return None;
    }
    match vectors::count(store, project) {
        Ok(0) => return None,
        Ok(_) => {}
        Err(e) => {
            crate::log_error!("could not count the folder's vectors: {e:?}");
            return None;
        }
    }
    let text = format!("{}{}", search_model::QUERY_PREFIX, question);
    match state.embedder.embed(app, &[text]).await {
        Ok(vecs) => match vecs.first() {
            Some(raw) => vectors::prepare(raw),
            None => None,
        },
        Err(e) => {
            crate::log_error!("could not embed the question for search: {e:?}");
            None
        }
    }
}

/// The pure part, for tests: hybrid hits -> sources, at most `MAX_EXCERPTS`,
/// the same file and overlapping lines kept once (the better-ranked one).
pub fn to_sources(hits: Vec<Hit>) -> Vec<Source> {
    let mut kept: Vec<(String, u32, u32)> = Vec::new();
    let mut out = Vec::new();
    for hit in hits {
        if out.len() >= MAX_EXCERPTS {
            break;
        }
        let lines = hit.text.lines().count().max(1) as u32;
        let end = hit.start_line.saturating_add(lines.saturating_sub(1));
        let overlaps = kept.iter().any(|(rel, start, stop)| {
            *rel == hit.rel_path && hit.start_line <= *stop && *start <= end
        });
        if overlaps {
            continue;
        }
        kept.push((hit.rel_path.clone(), hit.start_line, end));
        out.push(Source {
            rel_path: hit.rel_path,
            start_line: hit.start_line,
            text: hit.text,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(chunk_id: i64, rel: &str, start_line: u32, text: &str) -> Hit {
        Hit {
            chunk_id,
            rel_path: rel.into(),
            start_line,
            text: text.into(),
            score: 10.0 - chunk_id as f64,
        }
    }

    #[test]
    fn caps_at_the_most_excerpts() {
        let hits: Vec<Hit> = (0..12)
            .map(|i| hit(i, &format!("f{i}.txt"), 1, "one line"))
            .collect();
        let sources = to_sources(hits);
        assert_eq!(sources.len(), MAX_EXCERPTS);
        assert_eq!(sources[0].rel_path, "f0.txt");
    }

    #[test]
    fn overlapping_lines_of_one_file_are_kept_once() {
        let hits = vec![
            hit(0, "a.txt", 1, "line one\nline two\nline three"),
            // Same file, overlaps lines 2-4: dropped in favour of the first.
            hit(1, "a.txt", 2, "line two\nline three\nline four"),
            // Same file, starts after line 3 ends: kept.
            hit(2, "a.txt", 4, "line four"),
            // Another file: kept even at the same start.
            hit(3, "b.txt", 2, "other"),
        ];
        let sources = to_sources(hits);
        let got: Vec<(&str, u32)> = sources
            .iter()
            .map(|s| (s.rel_path.as_str(), s.start_line))
            .collect();
        assert_eq!(got, vec![("a.txt", 1), ("a.txt", 4), ("b.txt", 2)]);
        assert_eq!(sources[0].text, "line one\nline two\nline three");
    }
}
