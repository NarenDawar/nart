//! A project's folder index: finding files, splitting them into chunks,
//! keeping the index current, and searching it by keyword.
//!
//! `Indexing` remembers which projects are being indexed right now, so a
//! cancel can reach the running job, and a request made during a run queues
//! one more run instead of starting a second job (the folder may have changed).

pub mod chunk;
pub mod embedder;
pub mod hybrid;
pub mod index;
pub mod retrieve;
pub mod search;
pub mod search_model;
pub mod vectors;
pub mod walk;

use crate::AppState;
use crate::store::Store;
use crate::store::projects::ProjectId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};
use tauri_specta::Event;

/// A running job: its cancel flag, and whether another run was asked for.
struct Job {
    cancel: Arc<AtomicBool>,
    again: bool,
}

/// The jobs running now.
#[derive(Default)]
pub struct Indexing {
    jobs: Mutex<HashMap<ProjectId, Job>>,
}

impl Indexing {
    fn lock(&self) -> MutexGuard<'_, HashMap<ProjectId, Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_running(&self, project: ProjectId) -> bool {
        self.lock().contains_key(&project)
    }

    /// Asks the running job for `project` to stop after its current file.
    pub fn cancel(&self, project: ProjectId) {
        if let Some(job) = self.lock().get(&project) {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Claims the slot for `project`. `None` when a job already holds it:
    /// that job then runs once more when it finishes.
    fn begin(&self, project: ProjectId) -> Option<Arc<AtomicBool>> {
        let mut jobs = self.lock();
        if let Some(job) = jobs.get_mut(&project) {
            job.again = true;
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        jobs.insert(
            project,
            Job {
                cancel: cancel.clone(),
                again: false,
            },
        );
        Some(cancel)
    }

    /// Ends a run. `Some(fresh cancel flag)` when another run was asked for
    /// meanwhile: the caller keeps the slot and runs again.
    /// Asks every running job to stop (delete all data).
    pub fn cancel_all(&self) {
        for job in self.lock().values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn finish(&self, project: ProjectId) -> Option<Arc<AtomicBool>> {
        let mut jobs = self.lock();
        match jobs.get_mut(&project) {
            Some(job) if job.again => {
                job.again = false;
                job.cancel = Arc::new(AtomicBool::new(false));
                Some(job.cancel.clone())
            }
            _ => {
                jobs.remove(&project);
                None
            }
        }
    }
}

fn failure(store: Option<&Store>, project: ProjectId, problem: String) -> index::IndexStatus {
    let mut status = store
        .and_then(|s| index::status(s, project).ok())
        .unwrap_or(index::IndexStatus {
            project_id: project,
            running: false,
            files_done: 0,
            files_total: 0,
            indexed_files: 0,
            skipped_files: 0,
            left_out: 0,
            chunks: 0,
            vectors: 0,
            indexed_at: None,
            problem: None,
        });
    status.running = false;
    status.problem = Some(problem);
    status
}

/// Starts indexing `project` in the background. Does nothing when a job for
/// it is already running, or there is no store to read.
pub fn start(app: &AppHandle, project: ProjectId) {
    let Some(mut cancel) = app.state::<AppState>().indexing.begin(project) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let progress_app = app.clone();
        let progress = move |status: index::IndexStatus| {
            let _ = progress_app.emit(<index::IndexStatus as Event>::NAME, status);
        };
        loop {
            match state.store() {
                Ok(store) => {
                    let result = index::update(&store, project, &progress, &cancel)
                        .and_then(|_| add_meaning(&app, &store, project, &progress, &cancel));
                    if let Err(e) = result {
                        progress(failure(Some(&store), project, e.to_string()));
                    }
                }
                Err(e) => progress(failure(None, project, e.to_string())),
            }
            match state.indexing.finish(project) {
                Some(next) => cancel = next,
                None => break,
            }
        }
    });
}

/// After the keyword pass: meaning vectors for chunks that lack one, when
/// the search model is installed. Runs on the indexing thread, so it waits
/// on the search engine with `block_on`.
fn add_meaning(
    app: &AppHandle,
    store: &Store,
    project: ProjectId,
    progress: &dyn Fn(index::IndexStatus),
    cancel: &AtomicBool,
) -> crate::error::Result<()> {
    let state = app.state::<AppState>();
    if !search_model::installed(&state.models_dir()?) {
        return Ok(());
    }
    let embed = |texts: &[String]| tauri::async_runtime::block_on(state.embedder.embed(app, texts));
    let report = |_done: u32, _total: u32| {
        if let Ok(mut st) = index::status(store, project) {
            st.running = true;
            progress(st);
        }
    };
    index::embed_missing(store, project, &embed, &report, cancel)?;
    if let Ok(st) = index::status(store, project) {
        progress(st);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_job_per_project_and_cancel_reaches_it() {
        let jobs = Indexing::default();
        let id = ProjectId(1);
        let first = jobs.begin(id).unwrap();
        assert!(jobs.is_running(id));
        assert!(jobs.begin(id).is_none());
        jobs.cancel(id);
        assert!(first.load(Ordering::Relaxed));
        // The second request queued one more run, with a fresh flag.
        let again = jobs.finish(id).expect("runs again");
        assert!(!again.load(Ordering::Relaxed));
        assert!(jobs.is_running(id));
        assert!(jobs.finish(id).is_none());
        assert!(!jobs.is_running(id));
        // Finishing twice, or cancelling nothing, is harmless.
        assert!(jobs.finish(id).is_none());
        jobs.cancel(id);
        let second = jobs.begin(id).unwrap();
        assert!(!second.load(Ordering::Relaxed));
    }
}
