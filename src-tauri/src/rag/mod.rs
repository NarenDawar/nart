//! A project's folder index: finding files, splitting them into chunks,
//! keeping the index current, and searching it by keyword.
//!
//! `Indexing` remembers which projects are being indexed right now, so a
//! second request is a no-op and a cancel can reach the running job.

pub mod chunk;
pub mod index;
pub mod search;
pub mod walk;

use crate::AppState;
use crate::store::Store;
use crate::store::projects::ProjectId;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};
use tauri_specta::Event;

/// Cancel flags of the jobs running now.
#[derive(Default)]
pub struct Indexing {
    jobs: Mutex<HashMap<ProjectId, Arc<AtomicBool>>>,
}

impl Indexing {
    fn lock(&self) -> MutexGuard<'_, HashMap<ProjectId, Arc<AtomicBool>>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_running(&self, project: ProjectId) -> bool {
        self.lock().contains_key(&project)
    }

    /// Asks the running job for `project` to stop after its current file.
    pub fn cancel(&self, project: ProjectId) {
        if let Some(flag) = self.lock().get(&project) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Claims the slot for `project`; `None` when a job already holds it.
    fn begin(&self, project: ProjectId) -> Option<Arc<AtomicBool>> {
        let mut jobs = self.lock();
        if jobs.contains_key(&project) {
            return None;
        }
        let flag = Arc::new(AtomicBool::new(false));
        jobs.insert(project, flag.clone());
        Some(flag)
    }

    fn finish(&self, project: ProjectId) {
        self.lock().remove(&project);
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
    let Some(cancel) = app.state::<AppState>().indexing.begin(project) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let store = match state.store() {
            Ok(store) => store,
            Err(e) => {
                let _ = app.emit(
                    <index::IndexStatus as Event>::NAME,
                    failure(None, project, e.to_string()),
                );
                state.indexing.finish(project);
                return;
            }
        };

        let progress_app = app.clone();
        let progress = move |status: index::IndexStatus| {
            let _ = progress_app.emit(<index::IndexStatus as Event>::NAME, status);
        };

        let result = index::update(&store, project, &progress, &cancel);
        if let Err(e) = result {
            let _ = app.emit(
                <index::IndexStatus as Event>::NAME,
                failure(Some(&store), project, e.to_string()),
            );
        }
        state.indexing.finish(project);
    });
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
        jobs.finish(id);
        assert!(!jobs.is_running(id));
        // Finishing twice, or cancelling nothing, is harmless.
        jobs.finish(id);
        jobs.cancel(id);
        let second = jobs.begin(id).unwrap();
        assert!(!second.load(Ordering::Relaxed));
    }
}
