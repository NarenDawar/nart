//! The search engine: a second llama-server running the search model in
//! embedding mode, started the first time a meaning vector is needed and
//! stopped after `IDLE_STOP` with nothing asked of it.
//!
//! One start at a time: `slot` is an async mutex held across the start, so
//! two callers never launch two servers. A caller counts itself in `busy`
//! while it still holds `slot`, so the idle watcher (which also takes `slot`)
//! can never stop the server between a caller getting it and using it.

use crate::AppState;
use crate::engine::llama::{EngineState, LlamaEngine};
use crate::engine::sidecar::{CPU_ONLY_LAYERS, Supervisor, with_cpu_fallback};
use crate::error::{AppError, Result};
use crate::rag::search_model;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Runtime};

/// How long the server may sit unused before it is stopped.
pub const IDLE_STOP: Duration = Duration::from_secs(120);
/// How often the watcher looks.
const WATCH_EVERY: Duration = Duration::from_secs(15);
/// How long a stop waits for the server to exit.
const EXIT_WAIT: Duration = Duration::from_secs(5);

pub const MSG_NOT_INSTALLED: &str =
    "Download the search model first. It is in Settings, under Projects.";

struct Running {
    sup: Supervisor,
    last_used: Instant,
}

#[derive(Default)]
pub struct Embedder {
    slot: tokio::sync::Mutex<Option<Running>>,
    /// Requests in flight. Counted under `slot`, released by `Busy`'s drop.
    busy: Arc<AtomicUsize>,
}

/// One request's hold on the server; the watcher leaves it running meanwhile.
struct Busy {
    engine: Arc<LlamaEngine>,
    count: Arc<AtomicUsize>,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What a start needs: the engine program, the model, and whether to skip
/// the graphics chip (an earlier launch found none usable).
struct Launch {
    binary: PathBuf,
    model: PathBuf,
    cpu_only: bool,
}

impl Launch {
    async fn start(&self) -> Result<Supervisor> {
        if self.cpu_only {
            return Supervisor::start_embedding(&self.binary, &self.model, CPU_ONLY_LAYERS).await;
        }
        let (sup, _) = with_cpu_fallback(|layers| {
            Supervisor::start_embedding(&self.binary, &self.model, layers)
        })
        .await?;
        Ok(sup)
    }
}

impl Embedder {
    /// Meaning vectors for `texts`, starting the server if it is not running.
    pub async fn embed<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        texts: &[String],
    ) -> Result<Vec<Vec<f32>>> {
        let busy = self.take(app).await?;
        let out = busy.engine.embed(texts).await;
        self.touch().await;
        out
    }

    /// Whether the server is running now.
    pub async fn is_running(&self) -> bool {
        self.slot.lock().await.is_some()
    }

    async fn touch(&self) {
        if let Some(r) = self.slot.lock().await.as_mut() {
            r.last_used = Instant::now();
        }
    }

    /// The running server, counted as busy; starts it when needed.
    async fn take<R: Runtime>(&self, app: &AppHandle<R>) -> Result<Busy> {
        let mut slot = self.slot.lock().await;
        // A server the supervisor gave up on is replaced.
        if slot
            .as_ref()
            .is_some_and(|r| r.sup.engine().state() == EngineState::Unavailable)
            && let Some(old) = slot.take()
        {
            old.sup.stop();
        }
        if slot.is_none() {
            let launch = launch_for(app)?;
            let sup = launch.start().await?;
            *slot = Some(Running {
                sup,
                last_used: Instant::now(),
            });
            spawn_watcher(app.clone());
        }
        let running = slot.as_mut().expect("started above");
        running.last_used = Instant::now();
        self.busy.fetch_add(1, Ordering::SeqCst);
        Ok(Busy {
            engine: running.sup.engine(),
            count: self.busy.clone(),
        })
    }

    /// Stops the server if it has been idle for `IDLE_STOP`. Returns true
    /// when no server is left (so the watcher can end).
    async fn stop_if_idle(&self, idle: Duration) -> bool {
        let mut slot = self.slot.lock().await;
        let Some(r) = slot.as_ref() else {
            return true;
        };
        if self.busy.load(Ordering::SeqCst) > 0 || r.last_used.elapsed() < idle {
            return false;
        }
        if let Some(r) = slot.take() {
            stop_blocking(r.sup).await;
        }
        true
    }

    /// Stops the server now (app exit, delete all data). Waits for any
    /// request holding the start lock; a request in flight fails.
    pub async fn stop_now(&self) {
        let taken = self.slot.lock().await.take();
        if let Some(r) = taken {
            stop_blocking(r.sup).await;
        }
    }

    /// `stop_now` for synchronous callers (the exit handler). Never waits
    /// on the lock: at exit a start in progress is killed with the app.
    pub fn stop_now_blocking(&self) {
        if let Ok(mut slot) = self.slot.try_lock()
            && let Some(r) = slot.take()
            && !r.sup.stop_and_wait(EXIT_WAIT)
        {
            crate::log_error!(
                "the search engine did not exit in time; Windows ends it with the app"
            );
        }
    }
}

async fn stop_blocking(sup: Supervisor) {
    let _ = tokio::task::spawn_blocking(move || {
        if !sup.stop_and_wait(EXIT_WAIT) {
            crate::log_error!("the search engine did not exit in time");
        }
    })
    .await;
}

fn launch_for<R: Runtime>(app: &AppHandle<R>) -> Result<Launch> {
    let state = app.state::<AppState>();
    let models_dir = state.models_dir()?;
    if !search_model::installed(&models_dir) {
        return Err(AppError::Invalid(MSG_NOT_INSTALLED.into()));
    }
    let model = search_model::path(&models_dir);
    let cpu_only = state
        .store()
        .map(|s| crate::commands::settings::engine_cpu_only(&s))
        .unwrap_or(false);
    Ok(Launch {
        binary: Supervisor::bundled_binary(app)?,
        model,
        cpu_only,
    })
}

/// Stops the server once it has been idle long enough. One watcher per start:
/// it ends when the server is gone.
fn spawn_watcher<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(WATCH_EVERY).await;
            if app
                .state::<AppState>()
                .embedder
                .stop_if_idle(IDLE_STOP)
                .await
            {
                break;
            }
        }
    });
}
