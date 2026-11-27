//! Starts the llama-server sidecar and restarts it if it dies.
//!
//! The server binds `127.0.0.1` on a random free port and requires a
//! per-session random API key. A watcher checks the child every 250 ms; after
//! an unexpected exit it restarts the server on a new port (same key) and
//! points the shared `LlamaEngine` at it. More than 3 unexpected exits within
//! 60 s and it gives up: the engine turns `Unavailable` and requests fail with
//! `AppError::EngineUnavailable`.

use super::llama::{ENGINE_HOST, EngineState, LlamaEngine};
use crate::error::{AppError, Result};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

/// Default `-ngl`: offload every layer; llama.cpp keeps on the CPU whatever
/// does not fit.
pub const DEFAULT_GPU_LAYERS: i32 = 99;
/// How long a (re)start may take for the model to load.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(60);
const WATCH_EVERY: Duration = Duration::from_millis(250);
const LOG_LINES: usize = 80;

/// Sidecar name as listed in `bundle.externalBin` (without the target triple).
pub const SIDECAR_NAME: &str = "llama-server";

pub fn server_args(model: &Path, ctx: u32, gpu_layers: i32, port: u16, key: &str) -> Vec<String> {
    vec![
        "-m".into(),
        model.to_string_lossy().into_owned(),
        "-c".into(),
        ctx.to_string(),
        "-ngl".into(),
        gpu_layers.to_string(),
        "--host".into(),
        ENGINE_HOST.into(),
        "--port".into(),
        port.to_string(),
        "--api-key".into(),
        key.into(),
        "--jinja".into(),
        "--no-webui".into(),
    ]
}

/// Binds `127.0.0.1:0`, reads the port the OS picked, and releases it.
fn free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind((ENGINE_HOST, 0))?;
    Ok(l.local_addr()?.port())
}

/// 32 random bytes as hex.
fn random_key() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| AppError::Io(format!("no randomness: {e}")))?;
    Ok(hex::encode(b))
}

struct Launch {
    binary: PathBuf,
    model: PathBuf,
    ctx: u32,
    gpu_layers: i32,
    key: String,
}

struct Shared {
    engine: Arc<LlamaEngine>,
    child: Mutex<Option<Child>>,
    log: Arc<Mutex<VecDeque<String>>>,
    stop: CancellationToken,
}

pub struct Supervisor {
    shared: Arc<Shared>,
}

impl Supervisor {
    /// Resolves the bundled `llama-server` sidecar next to the app executable
    /// and starts it. Returns once the model is loaded.
    pub async fn start<R: Runtime>(
        app: &AppHandle<R>,
        model_path: &Path,
        ctx: u32,
        gpu_layers: i32,
    ) -> Result<Supervisor> {
        use tauri_plugin_shell::ShellExt;
        let cmd = app.shell().sidecar(SIDECAR_NAME).map_err(|e| {
            AppError::EngineUnavailable(format!(
                "The program that runs models is missing ({e}). Reinstall the app."
            ))
        })?;
        let binary = PathBuf::from(std::process::Command::from(cmd).get_program());
        Self::start_with_binary(&binary, model_path, ctx, gpu_layers).await
    }

    /// Starts llama-server from an explicit binary path. `start` uses this
    /// after resolving the sidecar; tests use it directly.
    pub async fn start_with_binary(
        binary: &Path,
        model_path: &Path,
        ctx: u32,
        gpu_layers: i32,
    ) -> Result<Supervisor> {
        let launch = Arc::new(Launch {
            binary: binary.to_path_buf(),
            // Absolute, because the server runs with its own folder as the working directory.
            model: std::path::absolute(model_path)?,
            ctx,
            gpu_layers,
            key: random_key()?,
        });
        let engine = Arc::new(LlamaEngine::new(0, launch.key.clone(), ctx));
        engine.set_state(EngineState::Starting);
        let shared = Arc::new(Shared {
            engine,
            child: Mutex::new(None),
            log: Arc::new(Mutex::new(VecDeque::new())),
            stop: CancellationToken::new(),
        });
        if let Err(e) = launch_and_wait(&shared, &launch).await {
            shared.engine.set_state(EngineState::Unavailable);
            kill_child(&shared);
            return Err(e);
        }
        shared.engine.set_state(EngineState::Ready);
        tokio::spawn(watch(shared.clone(), launch));
        Ok(Supervisor { shared })
    }

    /// The engine. The same `Arc` stays valid across restarts.
    pub fn engine(&self) -> Arc<LlamaEngine> {
        self.shared.engine.clone()
    }

    /// Stops the server and the watcher. Requests then fail with `EngineUnavailable`.
    pub fn stop(&self) {
        self.shared.stop.cancel();
        self.shared.engine.set_state(EngineState::Unavailable);
        kill_child(&self.shared);
    }

    /// Process id of the running server, if any.
    pub fn child_pid(&self) -> Option<u32> {
        self.shared
            .child
            .lock()
            .unwrap()
            .as_ref()
            .and_then(Child::id)
    }

    /// The server's most recent output lines, for diagnostics.
    pub fn recent_log(&self) -> Vec<String> {
        self.shared.log.lock().unwrap().iter().cloned().collect()
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn kill_child(shared: &Shared) {
    if let Some(mut c) = shared.child.lock().unwrap().take() {
        let _ = c.start_kill();
    }
}

/// Spawns the server on a fresh port and waits for `/health`. On success the
/// child is stored in `shared.child` and the engine points at the new port.
async fn launch_and_wait(shared: &Shared, launch: &Launch) -> Result<()> {
    let port = free_port()?;
    let mut cmd = Command::new(&launch.binary);
    cmd.args(server_args(
        &launch.model,
        launch.ctx,
        launch.gpu_layers,
        port,
        &launch.key,
    ))
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    if let Some(dir) = launch.binary.parent() {
        // The server's DLLs sit next to it.
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| {
        AppError::EngineUnavailable(format!("The program that runs models could not start ({e}). Reinstall the app, or check whether antivirus software blocked it."))
    })?;
    for pipe in [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
    ]
    .into_iter()
    .flatten()
    {
        let log = shared.log.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(pipe).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut l = log.lock().unwrap();
                if l.len() == LOG_LINES {
                    l.pop_front();
                }
                l.push_back(line);
            }
        });
    }
    shared.engine.set_port(port);
    *shared.child.lock().unwrap() = Some(child);

    let deadline = Instant::now() + HEALTH_TIMEOUT;
    loop {
        if shared.stop.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        if let Some(code) = exited(shared) {
            return Err(AppError::EngineUnavailable(format!(
                "The model closed while loading ({code}). The model file may be damaged or too big for this PC. Try downloading it again or pick a smaller model."
            )));
        }
        if shared.engine.health_ok().await {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(AppError::EngineUnavailable(
                "The model took too long to load. Try a smaller model.".into(),
            ));
        }
        tokio::time::sleep(WATCH_EVERY).await;
    }
}

/// `Some(description)` if the stored child has exited (or there is none).
fn exited(shared: &Shared) -> Option<String> {
    let mut guard = shared.child.lock().unwrap();
    match guard.as_mut() {
        None => Some("no process".into()),
        Some(c) => match c.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            Ok(None) => None,
            Err(e) => Some(e.to_string()),
        },
    }
}

/// Watches the child and restarts it after unexpected exits.
async fn watch(shared: Arc<Shared>, launch: Arc<Launch>) {
    let mut exits: VecDeque<Instant> = VecDeque::new();
    loop {
        tokio::select! {
            _ = shared.stop.cancelled() => return,
            _ = tokio::time::sleep(WATCH_EVERY) => {}
        }
        if exited(&shared).is_none() {
            continue;
        }
        shared.engine.set_state(EngineState::Starting);
        // Restart, retrying failed starts, until it runs or the cap is hit.
        loop {
            let now = Instant::now();
            exits.push_back(now);
            while exits
                .front()
                .is_some_and(|t| now.duration_since(*t) > RESTART_WINDOW)
            {
                exits.pop_front();
            }
            if exits.len() > MAX_RESTARTS {
                shared.engine.set_state(EngineState::Unavailable);
                kill_child(&shared);
                return;
            }
            match launch_and_wait(&shared, &launch).await {
                Ok(()) => {
                    shared.engine.set_state(EngineState::Ready);
                    break;
                }
                Err(AppError::Cancelled) => return,
                Err(_) => kill_child(&shared),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_args_bind_localhost_with_key() {
        let a = server_args(Path::new("m.gguf"), 8192, 99, 51234, "k");
        assert!(a.windows(2).any(|w| w == ["--host", "127.0.0.1"]));
        assert!(a.windows(2).any(|w| w == ["--api-key", "k"]));
        assert!(a.contains(&"--jinja".to_string()));
    }

    #[test]
    fn server_args_carry_model_ctx_layers_port() {
        let a = server_args(Path::new("m.gguf"), 8192, 99, 51234, "k");
        for pair in [
            ["-m", "m.gguf"],
            ["-c", "8192"],
            ["-ngl", "99"],
            ["--port", "51234"],
        ] {
            assert!(a.windows(2).any(|w| w == pair), "missing {pair:?}");
        }
        assert!(a.contains(&"--no-webui".to_string()));
    }

    #[test]
    fn key_is_64_hex_chars_and_random() {
        let a = random_key().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, random_key().unwrap());
    }

    #[test]
    fn free_port_is_nonzero() {
        assert_ne!(free_port().unwrap(), 0);
    }

    #[tokio::test]
    async fn missing_binary_is_engine_unavailable() {
        let r = Supervisor::start_with_binary(
            Path::new("no-such-llama-server.exe"),
            Path::new("m.gguf"),
            2048,
            0,
        )
        .await;
        assert!(matches!(r, Err(AppError::EngineUnavailable(_))));
    }
}
