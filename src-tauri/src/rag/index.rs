//! Keeping a project's folder index in line with the folder.
//!
//! The index is copies of the folder's readable text, held in the notebook;
//! nothing in the folder is written. A file is read again only when its size
//! or modification time changed, so a run with no changes touches no rows.

use super::{chunk, search_model, vectors, walk};
use crate::chat::attachments;
use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::projects::{self, ProjectId};
use rusqlite::params;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

/// Most text (in bytes) one project's index may hold.
pub const MAX_TEXT_BYTES: u64 = 50 * 1024 * 1024;

pub const MSG_FOLDER_UNREADABLE: &str =
    "The folder can't be read. Check that it still exists, or choose it again.";

/// What the project view and the progress event show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IndexStatus {
    pub project_id: ProjectId,
    pub running: bool,
    pub files_done: u32,
    pub files_total: u32,
    pub indexed_files: u32,
    pub skipped_files: u32,
    pub left_out: u32,
    pub chunks: u32,
    /// Chunks that have a meaning vector.
    pub vectors: u32,
    pub indexed_at: Option<i64>,
    pub problem: Option<String>,
}

impl tauri_specta::Event for IndexStatus {
    const NAME: &'static str = "rag://progress";
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn counts(store: &Store, project: ProjectId) -> Result<(u32, u32, u32, u32)> {
    let (indexed, skipped, chunks): (i64, i64, i64) = {
        let conn = store.conn();
        conn.query_row(
            "SELECT
                (SELECT count(*) FROM project_files WHERE project_id = ?1 AND status = 'ok'),
                (SELECT count(*) FROM project_files WHERE project_id = ?1 AND status = 'skipped'),
                (SELECT count(*) FROM chunks c
                   JOIN project_files f ON f.id = c.file_id
                  WHERE f.project_id = ?1)",
            params![project.0],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?
    };
    let vectors = vectors::count(store, project)?;
    Ok((
        indexed.max(0) as u32,
        skipped.max(0) as u32,
        chunks.max(0) as u32,
        vectors,
    ))
}

#[allow(clippy::too_many_arguments)]
fn report(
    store: &Store,
    project: ProjectId,
    running: bool,
    files_done: u32,
    files_total: u32,
    left_out: u32,
    indexed_at: Option<i64>,
    problem: Option<String>,
) -> IndexStatus {
    let (indexed_files, skipped_files, chunks, vectors) =
        counts(store, project).unwrap_or((0, 0, 0, 0));
    IndexStatus {
        project_id: project,
        running,
        files_done,
        files_total,
        indexed_files,
        skipped_files,
        left_out,
        chunks,
        vectors,
        indexed_at,
        problem,
    }
}

/// Counts for the project view, from the tables.
pub fn status(store: &Store, project: ProjectId) -> Result<IndexStatus> {
    let p = projects::get(store, project)?;
    let (indexed_files, skipped_files, chunks, vectors) = counts(store, project)?;
    Ok(IndexStatus {
        project_id: project,
        running: false,
        files_done: 0,
        files_total: 0,
        indexed_files,
        skipped_files,
        left_out: 0,
        chunks,
        vectors,
        indexed_at: p.indexed_at,
        problem: None,
    })
}

/// Removes every index row of the project.
pub fn clear(store: &Store, project: ProjectId) -> Result<()> {
    let conn = store.conn();
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM chunks WHERE file_id IN
            (SELECT id FROM project_files WHERE project_id = ?1)",
        params![project.0],
    )?;
    tx.execute(
        "DELETE FROM project_files WHERE project_id = ?1",
        params![project.0],
    )?;
    tx.execute(
        "UPDATE projects SET indexed_at = NULL WHERE id = ?1",
        params![project.0],
    )?;
    tx.commit()?;
    Ok(())
}

/// Brings the index in line with the folder. Blocking: call it from
/// `spawn_blocking`. `progress` is called after every file and at the end;
/// `cancel` is checked between files and keeps whatever is done.
pub fn update(
    store: &Store,
    project: ProjectId,
    progress: &dyn Fn(IndexStatus),
    cancel: &AtomicBool,
) -> Result<IndexStatus> {
    let p = projects::get(store, project)?;
    let Some(folder) = p.folder.clone() else {
        clear(store, project)?;
        let st = status(store, project)?;
        progress(st.clone());
        return Ok(st);
    };

    let root = PathBuf::from(&folder);
    if !root.is_dir() {
        let mut st = status(store, project)?;
        st.problem = Some(MSG_FOLDER_UNREADABLE.to_string());
        progress(st.clone());
        return Ok(st);
    }

    let found = walk::walk(&root);
    let files_total = found.files.len().min(u32::MAX as usize) as u32;
    let mut left_out = found.left_out.min(u32::MAX as usize) as u32;

    // What the project has now: rel_path -> (id, size, mtime, status).
    let existing: HashMap<String, (i64, i64, i64, String)> = {
        let conn = store.conn();
        let mut stmt = conn.prepare(
            "SELECT id, rel_path, size, mtime, status FROM project_files WHERE project_id = ?1",
        )?;
        let rows = stmt.query_map(params![project.0], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|(id, rel, size, mtime, status)| (rel, (id, size, mtime, status)))
            .collect()
    };

    // Chunk text length per file, so unchanged files still count toward the cap.
    let text_len: HashMap<i64, i64> = {
        let conn = store.conn();
        let mut stmt = conn.prepare(
            "SELECT f.id, COALESCE(SUM(length(c.text)), 0)
               FROM project_files f
               LEFT JOIN chunks c ON c.file_id = f.id
              WHERE f.project_id = ?1
              GROUP BY f.id",
        )?;
        let rows = stmt.query_map(params![project.0], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        rows.collect::<rusqlite::Result<HashMap<_, _>>>()?
    };

    // Files that are gone lose their rows (chunks first, so the FTS trigger fires).
    {
        let present: HashSet<&str> = found.files.iter().map(|f| f.rel_path.as_str()).collect();
        let gone: Vec<i64> = existing
            .iter()
            .filter(|(rel, _)| !present.contains(rel.as_str()))
            .map(|(_, v)| v.0)
            .collect();
        if !gone.is_empty() {
            let conn = store.conn();
            let tx = conn.unchecked_transaction()?;
            for id in gone {
                tx.execute("DELETE FROM chunks WHERE file_id = ?1", params![id])?;
                tx.execute("DELETE FROM project_files WHERE id = ?1", params![id])?;
            }
            tx.commit()?;
        }
    }

    let mut used: u64 = 0;
    for f in &found.files {
        if let Some(v) = existing.get(&f.rel_path)
            && v.1 == f.size as i64
            && v.2 == f.mtime
        {
            used = used.saturating_add((*text_len.get(&v.0).unwrap_or(&0)).max(0) as u64);
        }
    }

    let mut done: u32 = 0;
    for f in &found.files {
        if cancel.load(Ordering::Relaxed) {
            let st = report(
                store,
                project,
                false,
                done,
                files_total,
                left_out,
                p.indexed_at,
                None,
            );
            progress(st.clone());
            return Ok(st);
        }

        let needs = match existing.get(&f.rel_path) {
            Some(v) => v.1 != f.size as i64 || v.2 != f.mtime,
            None => true,
        };

        if needs {
            match attachments::extract(&f.abs) {
                Err(e) => {
                    let note = e.to_string();
                    let conn = store.conn();
                    let tx = conn.unchecked_transaction()?;
                    if let Some(v) = existing.get(&f.rel_path) {
                        tx.execute("DELETE FROM chunks WHERE file_id = ?1", params![v.0])?;
                    }
                    tx.execute(
                        "INSERT INTO project_files (project_id, rel_path, size, mtime, status, note)
                         VALUES (?1, ?2, ?3, ?4, 'skipped', ?5)
                         ON CONFLICT(project_id, rel_path) DO UPDATE SET
                            size = excluded.size, mtime = excluded.mtime,
                            status = 'skipped', note = excluded.note",
                        params![project.0, f.rel_path, f.size as i64, f.mtime, note],
                    )?;
                    tx.commit()?;
                }
                Ok(extracted) => {
                    let text = extracted.text;
                    if used.saturating_add(text.len() as u64) > MAX_TEXT_BYTES {
                        left_out = left_out.saturating_add(1);
                        break;
                    }
                    let chunks = chunk::chunk(&text);
                    let conn = store.conn();
                    let tx = conn.unchecked_transaction()?;
                    if let Some(v) = existing.get(&f.rel_path) {
                        tx.execute("DELETE FROM chunks WHERE file_id = ?1", params![v.0])?;
                    }
                    tx.execute(
                        "INSERT INTO project_files (project_id, rel_path, size, mtime, status, note)
                         VALUES (?1, ?2, ?3, ?4, 'ok', NULL)
                         ON CONFLICT(project_id, rel_path) DO UPDATE SET
                            size = excluded.size, mtime = excluded.mtime,
                            status = 'ok', note = NULL",
                        params![project.0, f.rel_path, f.size as i64, f.mtime],
                    )?;
                    let file_id: i64 = tx.query_row(
                        "SELECT id FROM project_files WHERE project_id = ?1 AND rel_path = ?2",
                        params![project.0, f.rel_path],
                        |r| r.get(0),
                    )?;
                    for (ord, c) in chunks.iter().enumerate() {
                        tx.execute(
                            "INSERT INTO chunks (file_id, ord, start_line, text)
                             VALUES (?1, ?2, ?3, ?4)",
                            params![file_id, ord as i64, c.start_line as i64, c.text],
                        )?;
                    }
                    tx.commit()?;
                    used = used.saturating_add(text.len() as u64);
                }
            }
        }

        done = done.saturating_add(1);
        let st = report(
            store,
            project,
            true,
            done,
            files_total,
            left_out,
            p.indexed_at,
            None,
        );
        progress(st);
    }

    let now = now_secs();
    store.conn().execute(
        "UPDATE projects SET indexed_at = ?1 WHERE id = ?2",
        params![now, project.0],
    )?;
    let st = report(
        store,
        project,
        false,
        done,
        files_total,
        left_out,
        Some(now),
        None,
    );
    progress(st.clone());
    Ok(st)
}

const MSG_BAD_VECTOR: &str = "The search model sent a vector this app could not use. Try again.";

/// Gives every chunk of the project without a vector one, [`BATCH`] at a
/// time, oldest first. `embed` turns texts into raw vectors (prepared here
/// with [`vectors::prepare`]; a vector that cannot be prepared is an error).
/// Checks `cancel` before each batch; calls `progress(done, total)` after each
/// batch, with `total` the number of chunks without a vector at the start.
/// Returns how many were added.
#[allow(clippy::type_complexity)]
pub fn embed_missing(
    store: &Store,
    project: ProjectId,
    embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>,
    progress: &dyn Fn(u32, u32),
    cancel: &AtomicBool,
) -> Result<u32> {
    let (_, _, chunks, with_vector) = counts(store, project)?;
    let total = chunks.saturating_sub(with_vector);
    let mut done: u32 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let batch = vectors::missing(store, project, search_model::BATCH)?;
        if batch.is_empty() {
            break;
        }
        let texts: Vec<String> = batch.iter().map(|(_, text)| text.clone()).collect();
        let raw = embed(&texts)?;
        if raw.len() != batch.len() {
            return Err(AppError::Failed(MSG_BAD_VECTOR.into()));
        }
        for ((chunk_id, _), raw_vec) in batch.iter().zip(raw.iter()) {
            let prepared =
                vectors::prepare(raw_vec).ok_or_else(|| AppError::Failed(MSG_BAD_VECTOR.into()))?;
            vectors::store(store, *chunk_id, &prepared)?;
        }
        done = done.saturating_add(batch.len() as u32);
        progress(done, total);
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rag::search;
    use crate::store::projects;
    use crate::store::testutil::fresh;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    fn project_with_folder(store: &Store, root: &Path) -> ProjectId {
        let p = projects::create(store, "Project").unwrap();
        let id = p.id;
        projects::set_folder(store, id, Some(root.to_str().unwrap())).unwrap();
        id
    }

    fn write(dir: &Path, rel: &str, body: &str) {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, body).unwrap();
    }

    fn run(store: &Store, id: ProjectId) -> IndexStatus {
        let cancel = AtomicBool::new(false);
        update(store, id, &|_| {}, &cancel).unwrap()
    }

    fn chunk_ids(store: &Store) -> Vec<i64> {
        let conn = store.conn();
        let mut stmt = conn.prepare("SELECT id FROM chunks ORDER BY id").unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn indexes_text_and_skips_a_binary_file_with_a_note() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "notes.md", "alpha budget\n\nsecond paragraph");
        write(root.path(), "data.txt", "beta words");
        std::fs::write(root.path().join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
        let id = project_with_folder(&store, root.path());

        let st = run(&store, id);
        assert_eq!(st.indexed_files, 2);
        assert_eq!(st.skipped_files, 1);
        assert!(st.chunks >= 2);
        assert!(st.indexed_at.is_some());
        let note: Option<String> = store
            .conn()
            .query_row(
                "SELECT note FROM project_files WHERE rel_path = 'blob.bin'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(note.is_some_and(|n| !n.is_empty()));
        assert_eq!(search::keyword(&store, id, "budget", 10).unwrap().len(), 1);
        assert!(search::keyword(&store, id, "blob", 10).unwrap().is_empty());
    }

    #[test]
    fn a_second_run_with_no_changes_changes_no_chunk_ids() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "one two three");
        let id = project_with_folder(&store, root.path());
        run(&store, id);
        let before = chunk_ids(&store);
        let st = run(&store, id);
        assert_eq!(chunk_ids(&store), before);
        assert_eq!(st.indexed_files, 1);
        assert!(st.indexed_at.is_some());
    }

    #[test]
    fn changing_a_file_replaces_only_its_chunks() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "old alpha");
        write(root.path(), "b.txt", "kept beta");
        let id = project_with_folder(&store, root.path());
        run(&store, id);
        let old_ids = chunk_ids(&store);
        // Make sure the mtimes differ from the stored row.
        std::thread::sleep(std::time::Duration::from_secs(1));
        write(root.path(), "a.txt", "new gamma");
        run(&store, id);
        assert!(search::keyword(&store, id, "gamma", 10).unwrap().len() == 1);
        assert!(search::keyword(&store, id, "alpha", 10).unwrap().is_empty());
        assert_eq!(
            search::keyword(&store, id, "beta", 10).unwrap()[0].rel_path,
            "b.txt"
        );
        // b.txt's chunk is untouched.
        let now_ids = chunk_ids(&store);
        assert!(old_ids.iter().any(|id| now_ids.contains(id)));
        assert!(old_ids.iter().any(|id| !now_ids.contains(id)));
    }

    #[test]
    fn deleting_a_file_removes_its_rows_and_search_hits() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "unique zebra");
        write(root.path(), "b.txt", "kept");
        let id = project_with_folder(&store, root.path());
        run(&store, id);
        assert_eq!(search::keyword(&store, id, "zebra", 10).unwrap().len(), 1);
        std::fs::remove_file(root.path().join("a.txt")).unwrap();
        let st = run(&store, id);
        assert_eq!(st.indexed_files, 1);
        assert!(search::keyword(&store, id, "zebra", 10).unwrap().is_empty());
        let files: i64 = store
            .conn()
            .query_row(
                "SELECT count(*) FROM project_files WHERE rel_path = 'a.txt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(files, 0);
    }

    #[test]
    fn a_missing_folder_sets_a_problem_and_keeps_the_rows() {
        let (_d, _k, store) = fresh();
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("notes");
        std::fs::create_dir(&root).unwrap();
        write(&root, "a.txt", "kept words");
        let id = project_with_folder(&store, &root);
        let first = run(&store, id);
        let chunks_before = first.chunks;
        std::fs::remove_dir_all(&root).unwrap();
        let st = run(&store, id);
        assert_eq!(st.problem.as_deref(), Some(MSG_FOLDER_UNREADABLE));
        assert_eq!(st.chunks, chunks_before);
        assert_eq!(st.indexed_at, first.indexed_at);
        assert_eq!(search::keyword(&store, id, "kept", 10).unwrap().len(), 1);
    }

    #[test]
    fn the_cancel_flag_stops_after_the_file_it_was_set_on() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "alpha");
        write(root.path(), "b.txt", "beta");
        write(root.path(), "c.txt", "gamma");
        let id = project_with_folder(&store, root.path());
        let cancel = AtomicBool::new(false);
        let seen = std::cell::Cell::new(0u32);
        let st = update(
            &store,
            id,
            &|s| {
                seen.set(s.files_done);
                if s.files_done >= 2 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        )
        .unwrap();
        assert_eq!(seen.get(), 2);
        assert!(st.files_done <= 2, "{st:?}");
        assert!(st.chunks <= 2, "{st:?}");
        assert!(st.indexed_at.is_none());
    }

    #[test]
    fn no_folder_clears_the_index() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "words");
        let id = project_with_folder(&store, root.path());
        run(&store, id);
        projects::set_folder(&store, id, None).unwrap();
        let st = run(&store, id);
        assert_eq!(st.indexed_files, 0);
        assert_eq!(st.chunks, 0);
        assert!(st.indexed_at.is_none());
    }

    fn project_with_chunks(store: &Store, n: usize) -> ProjectId {
        let p = projects::create(store, "P").unwrap();
        let conn = store.conn();
        conn.execute(
            "INSERT INTO project_files (project_id, rel_path, size, mtime, status)
             VALUES (?1, 'a.txt', 0, 0, 'ok')",
            params![p.id.0],
        )
        .unwrap();
        let file_id = conn.last_insert_rowid();
        for i in 0..n {
            conn.execute(
                "INSERT INTO chunks (file_id, ord, start_line, text) VALUES (?1, ?2, 1, ?3)",
                params![file_id, i as i64, format!("chunk {i}")],
            )
            .unwrap();
        }
        p.id
    }

    fn unit_vector() -> Vec<f32> {
        vec![1.0f32; crate::rag::vectors::DIMS]
    }

    #[test]
    fn embed_missing_works_in_batches_and_reruns_add_nothing() {
        let (_d, _k, store) = fresh();
        let id = project_with_chunks(&store, 20);
        let calls = std::cell::Cell::new(0u32);
        let seen = std::cell::RefCell::new(Vec::new());
        let embed = |texts: &[String]| {
            calls.set(calls.get() + 1);
            Ok::<_, AppError>(texts.iter().map(|_| unit_vector()).collect())
        };
        let progress = |done: u32, total: u32| seen.borrow_mut().push((done, total));

        let added = embed_missing(&store, id, &embed, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!(added, 20);
        assert_eq!(calls.get(), 2, "20 chunks are 16 + 4");
        assert_eq!(*seen.borrow(), vec![(16, 20), (20, 20)]);
        assert_eq!(crate::rag::vectors::count(&store, id).unwrap(), 20);
        assert_eq!(status(&store, id).unwrap().vectors, 20);

        // Everything has a vector now: a rerun adds nothing.
        let added = embed_missing(&store, id, &embed, &progress, &AtomicBool::new(false)).unwrap();
        assert_eq!(added, 0);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn cancel_stops_between_batches() {
        let (_d, _k, store) = fresh();
        let id = project_with_chunks(&store, 20);
        let cancel = AtomicBool::new(false);
        let calls = std::cell::Cell::new(0u32);
        let embed = |texts: &[String]| {
            calls.set(calls.get() + 1);
            Ok::<_, AppError>(texts.iter().map(|_| unit_vector()).collect())
        };
        let progress = |done: u32, _total: u32| {
            if done >= 16 {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let added = embed_missing(&store, id, &embed, &progress, &cancel).unwrap();
        assert_eq!(added, 16);
        assert_eq!(calls.get(), 1, "the second batch is not embedded");
        assert_eq!(crate::rag::vectors::count(&store, id).unwrap(), 16);
    }

    fn chunk_vectors(store: &Store) -> i64 {
        store
            .conn()
            .query_row("SELECT count(*) FROM chunk_vectors", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn clearing_the_index_removes_chunk_vectors_too() {
        let (_d, _k, store) = fresh();
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "a.txt", "alpha beta");
        let id = project_with_folder(&store, root.path());
        run(&store, id);
        for chunk_id in chunk_ids(&store) {
            crate::rag::vectors::store(&store, chunk_id, &unit_vector()).unwrap();
        }
        assert!(chunk_vectors(&store) > 0);
        clear(&store, id).unwrap();
        assert_eq!(chunk_vectors(&store), 0);
    }
}
