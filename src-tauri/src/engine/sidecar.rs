//! Starts the llama-server sidecar and restarts it if it dies.
//!
//! The server binds `127.0.0.1` on a random free port and requires a
//! per-session random API key, passed in the `LLAMA_API_KEY` environment
//! variable so it never shows in the process command line.
//!
//! A watcher checks the child every 250 ms. After an unexpected exit it
//! restarts the server on a new port (same key) and points the shared
//! `LlamaEngine` at it. A launch is "bad" if it never reaches Ready or dies
//! within 60 s of becoming Ready; after 3 bad launches in a row it gives up:
//! the engine turns `Unavailable` and requests fail with
//! `AppError::EngineUnavailable`. Every launch is bounded by the 120 s health
//! timeout, so giving up always happens in bounded time.
//!
//! `stop()` and the watcher share one lock, so a restart that finishes after
//! `stop()` kills its new child and never marks the engine Ready.

use super::llama::{DiagLog, ENGINE_HOST, EngineState, LlamaEngine, MSG_GAVE_UP, push_log};
use crate::error::{AppError, Result};
use crate::hardware::HardwareInfo;
use async_trait::async_trait;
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
/// Most tokens one picture may take (`--image-max-tokens`).
pub const IMAGE_MAX_TOKENS: u32 = 1024;
/// `-ngl` for the processor-only fallback.
pub const CPU_ONLY_LAYERS: i32 = 0;
/// Shown when the graphics start failed and the model runs on the processor.
pub const MSG_CPU_ONLY: &str = "Running on the processor. Replies will be slower.";

/// The engine program is missing or Windows would not run it. Antivirus
/// software quarantining the unsigned server is the usual cause.
pub fn msg_engine_blocked() -> String {
    let app = crate::brand::APP_NAME;
    format!(
        "{app} could not start the part of the app that runs models. Antivirus software may have moved or blocked it. Open your antivirus, restore or allow the file named llama-server from the {app} folder, then try again. If that does not help, reinstall {app}."
    )
}

/// Maps a failed spawn to a plain error: a missing file or a refusal
/// (access denied, flagged as a virus, blocked by policy) is `EngineBlocked`.
pub(crate) fn spawn_error(e: &std::io::Error) -> AppError {
    use std::io::ErrorKind;
    // 5 access denied, 225 ERROR_VIRUS_INFECTED, 226 ERROR_VIRUS_DELETED,
    // 1260 blocked by group policy, 4551 blocked by application control.
    let refused = matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied)
        || matches!(e.raw_os_error(), Some(2 | 3 | 5 | 225 | 226 | 1260 | 4551));
    if refused {
        AppError::EngineBlocked(msg_engine_blocked())
    } else {
        AppError::EngineUnavailable(
            "The program that runs models could not start. Restart the computer and try again."
                .into(),
        )
    }
}

/// Every launch closed before printing a single line. Something stopped the
/// program from outside; antivirus software is by far the likeliest cause.
pub fn msg_engine_silent() -> String {
    let app = crate::brand::APP_NAME;
    format!(
        "The part of {app} that runs models closed as soon as it started, before it could say why. Antivirus software is the most likely cause. Open your antivirus, allow the file named llama-server from the {app} folder, then try again."
    )
}

fn is_silent_exit(e: &AppError) -> bool {
    matches!(e, AppError::EngineUnavailable(m) if *m == msg_engine_silent())
}

/// Starts with every layer on the graphics chip and, if that start fails,
/// tries once more on the processor only. Returns the started value and
/// whether it is running on the processor. A blocked or missing engine is
/// not retried: the processor start would fail the same way.
pub async fn with_cpu_fallback<T, F, Fut>(mut start: F) -> Result<(T, bool)>
where
    F: FnMut(i32) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    match start(DEFAULT_GPU_LAYERS).await {
        Ok(v) => Ok((v, false)),
        Err(e @ (AppError::EngineBlocked(_) | AppError::Cancelled)) => Err(e),
        Err(first) => match start(CPU_ONLY_LAYERS).await {
            Ok(v) => Ok((v, true)),
            // Both starts were stopped from outside before printing anything.
            Err(e) if is_silent_exit(&first) && is_silent_exit(&e) => {
                Err(AppError::EngineBlocked(msg_engine_silent()))
            }
            Err(e) => Err(e),
        },
    }
}
/// How long a (re)start may take for the model to load.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(120);
/// Bad launches in a row before giving up.
const MAX_BAD_LAUNCHES: u32 = 3;
/// A server that stays up this long after Ready counts as a good launch.
const HEALTHY_RUN: Duration = Duration::from_secs(60);
const WATCH_EVERY: Duration = Duration::from_millis(250);

/// Sidecar name as listed in `bundle.externalBin` (without the target triple).
pub const SIDECAR_NAME: &str = "llama-server";
/// llama-server reads `--api-key` from this variable (common/arg.cpp, b12329).
pub const API_KEY_ENV: &str = "LLAMA_API_KEY";

/// Command-line arguments. The API key is not among them; see `server_command`.
/// `small_batches`: the PC has no usable graphics chip (see
/// `small_batches_for`); the processor-only path (`-ngl 0`) always gets them.
/// `embedding`: start as an embedding server (`--embeddings --pooling last`),
/// with one prompt batch the size of the context.
pub fn server_args(
    model: &Path,
    projector: Option<&Path>,
    ctx: u32,
    gpu_layers: i32,
    port: u16,
    small_batches: bool,
    embedding: bool,
) -> Vec<String> {
    let mut args = vec![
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
        // One slot holding the whole `-c` context. The b12329 default is
        // `-np -1` (auto: several slots sharing one unified cache), which lets
        // a title or condense request eat into the room a reply was sized for.
        // `LlamaEngine` sends one generation at a time to match.
        "-np".into(),
        "1".into(),
        "--jinja".into(),
        "--no-webui".into(),
    ];
    if embedding {
        // Embedding server: mean-free "last" pooling, and one prompt batch
        // the size of the context, instead of the small progress batches.
        let ctx = ctx.to_string();
        args.extend([
            "-b".to_string(),
            ctx.clone(),
            "-ub".to_string(),
            ctx,
            "--embeddings".to_string(),
            "--pooling".to_string(),
            "last".to_string(),
        ]);
    } else if small_batches || gpu_layers == CPU_ONLY_LAYERS {
        // The server reports prompt progress once per batch. With the
        // default `-b 2048` one batch can take minutes on a processor; small
        // batches keep the events coming (see `engine::stall`). A working
        // graphics chip, integrated ones included, keeps the defaults.
        args.extend(["-b", CPU_BATCH, "-ub", CPU_BATCH].map(String::from));
    }
    if let Some(p) = projector
        && !embedding
    {
        args.extend([
            "--mmproj".into(),
            p.to_string_lossy().into_owned(),
            "--image-max-tokens".into(),
            IMAGE_MAX_TOKENS.to_string(),
        ]);
    }
    args
}

/// Prompt batch size (`-b` and `-ub`) on the processor-only path.
const CPU_BATCH: &str = "256";

/// Whether the server should get the processor's small batches from its
/// first launch: the PC lists no graphics adapter at all (the Microsoft
/// Basic Render Driver is already left out of `hw.gpus`), or an earlier
/// launch found no usable one (`remembered_cpu_only`, from
/// `says_no_usable_gpu`). Adapters are only listed on Windows, so elsewhere
/// only the remembered finding counts.
pub fn small_batches_for(hw: &HardwareInfo, remembered_cpu_only: bool) -> bool {
    remembered_cpu_only || (cfg!(windows) && hw.gpus.is_empty())
}

/// Whether a startup line from a server launched with GPU layers says it is
/// really running on the processor. b12329 wording (llama-common, llama and
/// ggml-vulkan):
/// - `warning: no usable GPU found, --gpu-layers option will be ignored`
/// - `load_tensors: offloaded 0/29 layers to GPU`
/// - `ggml_vulkan: No devices found.`
///
/// Matched loosely: case, prefixes and spacing may change between builds.
pub(crate) fn says_no_usable_gpu(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    if l.contains("no usable gpu") || (l.contains("ggml_vulkan") && l.contains("no devices")) {
        return true;
    }
    // "offloaded N/M layers to GPU" with N = 0.
    l.find("offloaded").is_some_and(|i| {
        let rest = l[i + "offloaded".len()..].trim_start();
        let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
        rest[n.len()..].starts_with('/') && n.parse::<u32>() == Ok(0) && l.contains("gpu")
    })
}

/// Whether a startup line says the server put at least one layer on the
/// graphics chip (`load_tensors: offloaded 29/29 layers to GPU`).
pub(crate) fn says_gpu_offload(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.find("offloaded").is_some_and(|i| {
        let rest = l[i + "offloaded".len()..].trim_start();
        let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
        rest[n.len()..].starts_with('/')
            && n.parse::<u32>().is_ok_and(|n| n > 0)
            && l.contains("gpu")
    })
}

/// Which llama-server build runs: the one bundled with the app (Vulkan,
/// with the processor as its fallback) or the optional CUDA build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    Standard,
    Cuda,
}

/// Whether the PC has an NVIDIA graphics card, the only kind the CUDA build helps.
pub fn has_nvidia(hw: &HardwareInfo) -> bool {
    hw.gpus
        .iter()
        .any(|g| g.vendor == crate::hardware::GpuVendor::Nvidia)
}

/// The CUDA build only when it is installed, an NVIDIA card is present and
/// it has not failed on this PC before; otherwise the bundled one.
pub fn choose_binary(
    bundled: &Path,
    cuda: Option<&Path>,
    hw: &HardwareInfo,
    cuda_failed: bool,
) -> (PathBuf, EngineKind) {
    match cuda {
        Some(c) if has_nvidia(hw) && !cuda_failed => (c.to_path_buf(), EngineKind::Cuda),
        _ => (bundled.to_path_buf(), EngineKind::Standard),
    }
}

/// With `use_cuda`, tries the CUDA build once on the graphics chip. If it
/// does not start (an old driver, a card that is gone), calls
/// `on_cuda_failed` once and starts the bundled build the usual way
/// (`with_cpu_fallback`). Never retries CUDA, so a failing build cannot
/// loop. Returns the value, whether it runs on the processor, and the kind.
pub async fn with_cuda_fallback<T, C, CF, S, SF>(
    use_cuda: bool,
    mut start_cuda: C,
    start_standard: S,
    on_cuda_failed: impl FnOnce(&AppError),
) -> Result<(T, bool, EngineKind)>
where
    C: FnMut(i32) -> CF,
    CF: std::future::Future<Output = Result<T>>,
    S: FnMut(i32) -> SF,
    SF: std::future::Future<Output = Result<T>>,
{
    if use_cuda {
        match start_cuda(DEFAULT_GPU_LAYERS).await {
            Ok(v) => return Ok((v, false, EngineKind::Cuda)),
            Err(e @ AppError::Cancelled) => return Err(e),
            Err(e) => on_cuda_failed(&e),
        }
    }
    let (v, cpu_only) = with_cpu_fallback(start_standard).await?;
    Ok((v, cpu_only, EngineKind::Standard))
}

/// The full server command: arguments, the key in `LLAMA_API_KEY`, no window.
#[allow(clippy::too_many_arguments)]
pub fn server_command(
    binary: &Path,
    model: &Path,
    projector: Option<&Path>,
    ctx: u32,
    gpu_layers: i32,
    port: u16,
    key: &str,
    small_batches: bool,
    embedding: bool,
) -> Command {
    let mut cmd = Command::new(binary);
    cmd.args(server_args(
        model,
        projector,
        ctx,
        gpu_layers,
        port,
        small_batches,
        embedding,
    ))
    .env(API_KEY_ENV, key)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
    if let Some(dir) = binary.parent().filter(|d| !d.as_os_str().is_empty()) {
        // The server's DLLs sit next to it.
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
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

/// A running server process.
pub(crate) trait Proc: Send {
    fn pid(&self) -> Option<u32>;
    /// `Some(description)` once the process has exited.
    fn exit_status(&mut self) -> Option<String>;
    fn kill(&mut self);
    /// Whether the process printed anything since it was spawned.
    fn had_output(&self) -> bool {
        true
    }
}

/// The real server process and whether any line came out of it.
struct ServerProc {
    child: Child,
    output: Arc<std::sync::atomic::AtomicBool>,
}

impl Proc for ServerProc {
    fn pid(&self) -> Option<u32> {
        self.child.pid()
    }
    fn exit_status(&mut self) -> Option<String> {
        self.child.exit_status()
    }
    fn kill(&mut self) {
        Proc::kill(&mut self.child);
    }
    fn had_output(&self) -> bool {
        self.output.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Proc for Child {
    fn pid(&self) -> Option<u32> {
        self.id()
    }
    fn exit_status(&mut self) -> Option<String> {
        match self.try_wait() {
            Ok(Some(s)) => Some(s.to_string()),
            Ok(None) => None,
            Err(e) => Some(e.to_string()),
        }
    }
    fn kill(&mut self) {
        let _ = self.start_kill();
    }
}

/// Spawns servers and checks their health. The real one runs llama-server;
/// tests use a fake.
#[async_trait]
pub(crate) trait Launcher: Send + Sync {
    fn spawn(&self, port: u16, log: &DiagLog) -> Result<Box<dyn Proc>>;
    async fn healthy(&self, engine: &LlamaEngine) -> bool;
    /// A launch asked for GPU layers but the server said it found no usable
    /// graphics chip (see `says_no_usable_gpu`).
    fn saw_no_usable_gpu(&self) -> bool {
        false
    }
    /// A launch put at least one layer on the graphics chip.
    fn saw_gpu_offload(&self) -> bool {
        false
    }
}

struct ServerLauncher {
    binary: PathBuf,
    model: PathBuf,
    projector: Option<PathBuf>,
    ctx: u32,
    gpu_layers: i32,
    key: String,
    small_batches: bool,
    embedding: bool,
    /// Set by the output readers; see `Launcher::saw_no_usable_gpu`.
    no_usable_gpu: Arc<std::sync::atomic::AtomicBool>,
    /// Set by the output readers; see `Launcher::saw_gpu_offload`.
    gpu_offload: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl Launcher for ServerLauncher {
    fn spawn(&self, port: u16, log: &DiagLog) -> Result<Box<dyn Proc>> {
        let mut child = server_command(
            &self.binary,
            &self.model,
            self.projector.as_deref(),
            self.ctx,
            self.gpu_layers,
            port,
            &self.key,
            self.small_batches,
            self.embedding,
        )
        .spawn()
        .map_err(|e| {
            push_log(log, format!("engine spawn failed: {e}"));
            spawn_error(&e)
        })?;
        // Dies with the app, even if the app itself is killed.
        #[cfg(windows)]
        if let Some(h) = child.raw_handle()
            && let Err(e) = super::job::tie_to_app(h)
        {
            push_log(log, format!("engine could not be tied to the app: {e}"));
        }
        let pipes: [Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>>; 2] = [
            child.stdout.take().map(|s| Box::new(s) as _),
            child.stderr.take().map(|s| Box::new(s) as _),
        ];
        let output = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // "0 layers offloaded" is expected when we asked for none.
        let watch_gpu = self.gpu_layers != CPU_ONLY_LAYERS;
        for pipe in pipes.into_iter().flatten() {
            let no_gpu = watch_gpu.then(|| self.no_usable_gpu.clone());
            let offload = watch_gpu.then(|| self.gpu_offload.clone());
            tokio::spawn(read_output(
                pipe,
                log.clone(),
                output.clone(),
                no_gpu,
                offload,
            ));
        }
        Ok(Box::new(ServerProc { child, output }))
    }

    async fn healthy(&self, engine: &LlamaEngine) -> bool {
        engine.health_ok().await
    }

    fn saw_no_usable_gpu(&self) -> bool {
        self.no_usable_gpu.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn saw_gpu_offload(&self) -> bool {
        self.gpu_offload.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Copies a server output pipe into the diagnostics log, line by line. Sets
/// `output` on the first line, `no_gpu` (when given) on a line that says
/// the server found no usable graphics chip, and `offload` (when given) on
/// a line that says it put layers on the graphics chip.
async fn read_output(
    pipe: impl tokio::io::AsyncRead + Unpin,
    log: DiagLog,
    output: Arc<std::sync::atomic::AtomicBool>,
    no_gpu: Option<Arc<std::sync::atomic::AtomicBool>>,
    offload: Option<Arc<std::sync::atomic::AtomicBool>>,
) {
    let mut lines = BufReader::new(pipe).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        output.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(flag) = &no_gpu
            && says_no_usable_gpu(&line)
        {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        if let Some(flag) = &offload
            && says_gpu_offload(&line)
        {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        push_log(&log, line);
    }
}

/// Decides when to stop restarting (see the module docs).
#[derive(Default)]
pub(crate) struct RestartPolicy {
    bad_in_a_row: u32,
    last_ready: Option<Instant>,
}

impl RestartPolicy {
    pub(crate) fn ready(&mut self, now: Instant) {
        self.last_ready = Some(now);
    }

    /// The server died after reaching Ready. Returns true to give up.
    pub(crate) fn died(&mut self, now: Instant) -> bool {
        match self.last_ready.take() {
            Some(t) if now.duration_since(t) >= HEALTHY_RUN => self.bad_in_a_row = 0,
            _ => self.bad_in_a_row += 1,
        }
        self.bad_in_a_row >= MAX_BAD_LAUNCHES
    }

    /// A launch never reached Ready. Returns true to give up.
    pub(crate) fn launch_failed(&mut self) -> bool {
        self.bad_in_a_row += 1;
        self.bad_in_a_row >= MAX_BAD_LAUNCHES
    }
}

struct Inner {
    child: Option<Box<dyn Proc>>,
    stopped: bool,
}

struct Shared {
    engine: Arc<LlamaEngine>,
    launcher: Arc<dyn Launcher>,
    inner: Mutex<Inner>,
    stop: CancellationToken,
    /// Cancelled once the watcher gives up for good (never by `stop()`).
    gave_up: CancellationToken,
    /// The give-up came from a silent death (antivirus).
    gave_up_silent: std::sync::atomic::AtomicBool,
}

impl Shared {
    /// Stores a new child unless stopped; a child spawned after `stop()` is killed.
    fn install(&self, mut proc: Box<dyn Proc>) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.stopped {
            proc.kill();
            return false;
        }
        if let Some(mut old) = g.child.replace(proc) {
            old.kill();
        }
        true
    }

    /// Sets the engine state unless stopped.
    fn set_state_live(&self, s: EngineState) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.stopped {
            return false;
        }
        self.engine.set_state(s);
        true
    }

    fn kill_child(&self) {
        if let Some(mut c) = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .child
            .take()
        {
            c.kill();
        }
    }

    /// `Some(status)` if the current child has exited (or there is none).
    /// `None` while it runs or once stopped.
    fn child_exited(&self) -> Option<String> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.stopped {
            return None;
        }
        match g.child.as_mut() {
            None => Some("no process".into()),
            Some(c) => c.exit_status(),
        }
    }

    fn child_had_output(&self) -> bool {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.child.as_ref().is_none_or(|c| c.had_output())
    }

    /// Stops for good and returns the killed child, if there was one.
    fn stop(&self) -> Option<Box<dyn Proc>> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.stopped = true;
        self.stop.cancel();
        self.engine.set_state(EngineState::Unavailable);
        let mut c = g.child.take()?;
        c.kill();
        Some(c)
    }

    fn give_up(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.engine.set_state(EngineState::Unavailable);
        if let Some(mut c) = g.child.take() {
            c.kill();
        }
    }
}

enum LaunchFail {
    Stopped,
    /// The child exited before it was ready.
    Exited(AppError),
    /// The child exited before it was ready without printing anything:
    /// stopped from outside (antivirus). Launching again would only trigger
    /// the same block, so this is never retried at the same setting.
    Silent,
    /// Could not spawn, or the model took too long to load.
    Other(AppError),
}

/// Spawns the server on a fresh port and waits until it is healthy. Any
/// failure kills the child it started.
async fn launch_once(shared: &Shared) -> std::result::Result<(), LaunchFail> {
    let port = free_port().map_err(LaunchFail::Other)?;
    let proc = shared
        .launcher
        .spawn(port, shared.engine.log())
        .map_err(LaunchFail::Other)?;
    shared.engine.set_port(port);
    if !shared.install(proc) {
        return Err(LaunchFail::Stopped);
    }
    let deadline = Instant::now() + HEALTH_TIMEOUT;
    loop {
        if shared.stop.is_cancelled() {
            shared.kill_child();
            return Err(LaunchFail::Stopped);
        }
        if let Some(code) = shared.child_exited() {
            // Give the pipe readers a moment to pick up the last lines.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let spoke = shared.child_had_output();
            shared.kill_child();
            push_log(
                shared.engine.log(),
                format!("engine exited while loading: {code}"),
            );
            if !spoke {
                return Err(LaunchFail::Silent);
            }
            return Err(LaunchFail::Exited(AppError::EngineUnavailable(
                "The model closed while loading. The model file may be damaged or too big for this PC. Try downloading it again or pick a smaller model.".into(),
            )));
        }
        if shared.launcher.healthy(&shared.engine).await {
            return Ok(());
        }
        if Instant::now() >= deadline {
            shared.kill_child();
            return Err(LaunchFail::Other(AppError::EngineUnavailable(
                "The model took too long to load. Try a smaller model.".into(),
            )));
        }
        tokio::select! {
            _ = shared.stop.cancelled() => {}
            _ = tokio::time::sleep(WATCH_EVERY) => {}
        }
    }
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
        projector: Option<&Path>,
        ctx: u32,
        gpu_layers: i32,
        small_batches: bool,
    ) -> Result<Supervisor> {
        let binary = Self::bundled_binary(app)?;
        Self::start_with_binary(
            &binary,
            model_path,
            projector,
            ctx,
            gpu_layers,
            small_batches,
        )
        .await
    }

    /// Path of the `llama-server` sidecar bundled next to the app executable.
    pub fn bundled_binary<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf> {
        use tauri_plugin_shell::ShellExt;
        let cmd = app
            .shell()
            .sidecar(SIDECAR_NAME)
            .map_err(|_| AppError::EngineBlocked(msg_engine_blocked()))?;
        Ok(PathBuf::from(
            std::process::Command::from(cmd).get_program(),
        ))
    }

    /// Starts llama-server from an explicit binary path. `start` uses this
    /// after resolving the sidecar; tests use it directly.
    pub async fn start_with_binary(
        binary: &Path,
        model_path: &Path,
        projector: Option<&Path>,
        ctx: u32,
        gpu_layers: i32,
        small_batches: bool,
    ) -> Result<Supervisor> {
        Self::start_with_binary_opts(
            binary,
            model_path,
            projector,
            ctx,
            gpu_layers,
            small_batches,
            false,
        )
        .await
    }

    /// Starts llama-server as an embedding server: a context of 8192, the
    /// small progress batches off, and `--embeddings --pooling last`.
    pub async fn start_embedding(
        binary: &Path,
        model_path: &Path,
        gpu_layers: i32,
    ) -> Result<Supervisor> {
        Self::start_with_binary_opts(binary, model_path, None, 8192, gpu_layers, false, true).await
    }

    async fn start_with_binary_opts(
        binary: &Path,
        model_path: &Path,
        projector: Option<&Path>,
        ctx: u32,
        gpu_layers: i32,
        small_batches: bool,
        embedding: bool,
    ) -> Result<Supervisor> {
        if !binary.is_file() {
            return Err(AppError::EngineBlocked(msg_engine_blocked()));
        }
        let key = random_key()?;
        let launcher = Arc::new(ServerLauncher {
            binary: binary.to_path_buf(),
            // Absolute, because the server runs with its own folder as the working directory.
            model: std::path::absolute(model_path)?,
            projector: projector.map(std::path::absolute).transpose()?,
            ctx,
            gpu_layers,
            key: key.clone(),
            small_batches,
            embedding,
            no_usable_gpu: Arc::default(),
            gpu_offload: Arc::default(),
        });
        Self::start_with_launcher(
            launcher,
            LlamaEngine::new(0, key, ctx).with_vision(projector.is_some()),
        )
        .await
    }

    /// Initial start: one retry on a fresh port if the child exits before it
    /// is ready (a port grabbed in between, a transient crash).
    pub(crate) async fn start_with_launcher(
        launcher: Arc<dyn Launcher>,
        engine: LlamaEngine,
    ) -> Result<Supervisor> {
        let engine = Arc::new(engine);
        engine.set_state(EngineState::Starting);
        let shared = Arc::new(Shared {
            engine,
            launcher,
            inner: Mutex::new(Inner {
                child: None,
                stopped: false,
            }),
            stop: CancellationToken::new(),
            gave_up: CancellationToken::new(),
            gave_up_silent: std::sync::atomic::AtomicBool::new(false),
        });
        let mut retried = false;
        loop {
            match launch_once(&shared).await {
                Ok(()) => break,
                Err(LaunchFail::Exited(_)) if !retried => {
                    retried = true;
                    push_log(shared.engine.log(), "engine start failed; retrying once");
                }
                Err(LaunchFail::Exited(e)) | Err(LaunchFail::Other(e)) => {
                    shared.give_up();
                    return Err(e);
                }
                Err(LaunchFail::Silent) => {
                    shared.give_up();
                    return Err(AppError::EngineUnavailable(msg_engine_silent()));
                }
                Err(LaunchFail::Stopped) => {
                    shared.give_up();
                    return Err(AppError::EngineUnavailable(MSG_GAVE_UP.into()));
                }
            }
        }
        shared.engine.set_state(EngineState::Ready);
        tokio::spawn(watch(shared.clone()));
        Ok(Supervisor { shared })
    }

    /// Whether a launch said this PC has no usable graphics chip, so the
    /// next start should use the processor's small batches.
    pub fn saw_no_usable_gpu(&self) -> bool {
        self.shared.launcher.saw_no_usable_gpu()
    }

    /// The server said it put layers on the graphics chip.
    pub fn saw_gpu_offload(&self) -> bool {
        self.shared.launcher.saw_gpu_offload()
    }

    /// The engine. The same `Arc` stays valid across restarts.
    pub fn engine(&self) -> Arc<LlamaEngine> {
        self.shared.engine.clone()
    }

    /// Stops the server and the watcher. Requests then fail with `EngineUnavailable`.
    pub fn stop(&self) {
        self.shared.stop();
    }

    /// `stop`, then waits up to `within` for the killed server to exit, so
    /// its memory and its file are released before the app goes away.
    /// Returns false if it was still running when the time was up.
    pub fn stop_and_wait(&self, within: Duration) -> bool {
        let Some(mut child) = self.shared.stop() else {
            return true;
        };
        let deadline = Instant::now() + within;
        loop {
            if child.exit_status().is_some() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Resolves once the watcher has given up restarting the server (true),
    /// or once the supervisor was stopped (false).
    pub async fn gave_up_or_stopped(&self) -> bool {
        tokio::select! {
            biased;
            _ = self.shared.gave_up.cancelled() => true,
            _ = self.shared.stop.cancelled() => false,
        }
    }

    /// Why the watcher gave up, as the error to show.
    pub fn give_up_error(&self) -> AppError {
        if self
            .shared
            .gave_up_silent
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            AppError::EngineBlocked(msg_engine_silent())
        } else {
            AppError::EngineUnavailable(MSG_GAVE_UP.into())
        }
    }

    /// Process id of the running server, if any.
    pub fn child_pid(&self) -> Option<u32> {
        self.shared
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .child
            .as_ref()
            .and_then(|c| c.pid())
    }

    /// The server's most recent output lines and raw errors, for diagnostics.
    pub fn recent_log(&self) -> Vec<String> {
        self.shared.engine.recent_log()
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.shared.stop();
    }
}

/// Watches the child and restarts it after unexpected exits.
async fn watch(shared: Arc<Shared>) {
    let mut policy = RestartPolicy::default();
    policy.ready(Instant::now());
    loop {
        tokio::select! {
            _ = shared.stop.cancelled() => return,
            _ = tokio::time::sleep(WATCH_EVERY) => {}
        }
        if shared.engine.take_hang() {
            // A reply went silent while it was the only request: the server
            // is alive but stuck. Kill it; the check below restarts it.
            push_log(
                shared.engine.log(),
                "engine stopped answering; restarting it",
            );
            shared.kill_child();
        }
        let Some(status) = shared.child_exited() else {
            continue;
        };
        push_log(shared.engine.log(), format!("engine exited: {status}"));
        if !shared.set_state_live(EngineState::Starting) {
            return;
        }
        let mut give_up = policy.died(Instant::now());
        while !give_up {
            match launch_once(&shared).await {
                Ok(()) => {
                    // A hang reported against the old server is history.
                    shared.engine.take_hang();
                    // Re-checks the stop flag under the lock.
                    if !shared.set_state_live(EngineState::Ready) {
                        shared.kill_child();
                        return;
                    }
                    policy.ready(Instant::now());
                    break;
                }
                Err(LaunchFail::Stopped) => {
                    shared.kill_child();
                    return;
                }
                Err(LaunchFail::Exited(_)) | Err(LaunchFail::Other(_)) => {
                    give_up = policy.launch_failed();
                }
                // Stopped from outside: relaunching would trigger it again.
                Err(LaunchFail::Silent) => {
                    shared
                        .gave_up_silent
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    give_up = true;
                }
            }
        }
        if give_up {
            push_log(shared.engine.log(), "engine kept failing; giving up");
            shared.give_up();
            shared.gave_up.cancel();
            return;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engine::Engine;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn server_args_bind_localhost_and_keep_key_out_of_argv() {
        let a = server_args(Path::new("m.gguf"), None, 8192, 99, 51234, false, false);
        assert!(a.windows(2).any(|w| w == ["--host", "127.0.0.1"]));
        assert!(a.contains(&"--jinja".to_string()));
        assert!(!a.iter().any(|s| s.contains("api-key")));

        let cmd = server_command(
            Path::new("srv.exe"),
            Path::new("m.gguf"),
            None,
            8192,
            99,
            51234,
            "sekrit",
            false,
            false,
        );
        let std = cmd.as_std();
        assert!(
            !std.get_args()
                .any(|s| s.to_string_lossy().contains("sekrit"))
        );
        assert!(
            std.get_envs()
                .any(|(k, v)| k == API_KEY_ENV && v.is_some_and(|v| v == "sekrit"))
        );
    }

    #[test]
    fn server_args_include_the_picture_addon_unless_embedding() {
        let addon = Path::new("mmproj-F16.gguf");
        let a = server_args(
            Path::new("m.gguf"),
            Some(addon),
            8192,
            99,
            51234,
            false,
            false,
        );
        assert!(
            a.windows(2).any(|w| w == ["--mmproj", "mmproj-F16.gguf"]),
            "{a:?}"
        );
        assert!(
            a.windows(2).any(|w| w == ["--image-max-tokens", "1024"]),
            "{a:?}"
        );
        let none = server_args(Path::new("m.gguf"), None, 8192, 99, 51234, false, false);
        assert!(!none.iter().any(|s| s == "--mmproj"), "{none:?}");
        assert!(!none.iter().any(|s| s == "--image-max-tokens"), "{none:?}");
        let embedding = server_args(Path::new("m.gguf"), Some(addon), 8192, 0, 51234, true, true);
        assert!(!embedding.iter().any(|s| s == "--mmproj"), "{embedding:?}");
        assert!(
            !embedding.iter().any(|s| s == "--image-max-tokens"),
            "{embedding:?}"
        );
    }

    #[test]
    fn server_args_carry_model_ctx_layers_port() {
        let a = server_args(Path::new("m.gguf"), None, 8192, 99, 51234, false, false);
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

    fn small_batch_flags(a: &[String]) -> bool {
        a.windows(2).any(|w| w == ["-b", "256"]) && a.windows(2).any(|w| w == ["-ub", "256"])
    }

    #[test]
    fn embedding_args_carry_pooling_and_ctx_batches() {
        let a = server_args(Path::new("m.gguf"), None, 8192, 0, 51234, true, true);
        assert!(
            a.windows(2).any(|w| w == ["--embeddings", "--pooling"]),
            "{a:?}"
        );
        assert!(a.windows(2).any(|w| w == ["--pooling", "last"]), "{a:?}");
        // One batch the size of the context, replacing the small batches.
        assert!(a.windows(2).any(|w| w == ["-b", "8192"]), "{a:?}");
        assert!(a.windows(2).any(|w| w == ["-ub", "8192"]), "{a:?}");
        assert!(!a.iter().any(|s| s == "256"), "{a:?}");
    }

    fn hw_with(gpus: Vec<crate::hardware::GpuInfo>) -> HardwareInfo {
        HardwareInfo {
            gpus,
            total_ram_bytes: 16 << 30,
            available_ram_bytes: 8 << 30,
            free_disk_bytes: None,
            cpu_name: "Some CPU".into(),
            cpu_threads: 8,
        }
    }

    /// This dev PC: an AMD iGPU that runs Vulkan at 52 tokens/s.
    fn igpu() -> crate::hardware::GpuInfo {
        crate::hardware::GpuInfo {
            name: "AMD Radeon(TM) Graphics".into(),
            vendor: crate::hardware::GpuVendor::Amd,
            dedicated_vram_bytes: 512 << 20,
            shared_bytes: 7 << 30,
            integrated: true,
        }
    }

    /// Startup lines captured from b12329-style output, by what they mean.
    const NO_GPU_LINES: &[&str] = &[
        "warning: no usable GPU found, --gpu-layers option will be ignored",
        "warning: no usable GPU found, --gpu-layers-draft option will be ignored",
        "load_tensors: offloaded 0/29 layers to GPU",
        "llm_load_tensors: OFFLOADED 0/33 LAYERS TO GPU",
        "ggml_vulkan: No devices found.",
    ];
    const GPU_LINES: &[&str] = &[
        "ggml_vulkan: Found 1 Vulkan devices:",
        "ggml_vulkan: 0 = AMD Radeon(TM) Graphics (AMD proprietary driver) | uma: 1 | fp16: 1",
        "llama_model_load_from_file_impl: using device Vulkan0 (AMD Radeon(TM) Graphics) - 7000 MiB free",
        "load_tensors: offloading 28 repeating layers to GPU",
        "load_tensors: offloaded 29/29 layers to GPU",
        "load_tensors: offloaded 10/29 layers to GPU",
        "load_tensors:   CPU_Mapped model buffer size =   308.23 MiB",
        "srv  load_model: loading model 'C:\\models\\m.gguf'",
    ];

    /// A PC that lists no graphics adapter (the Basic Render Driver is
    /// already left out) gets small batches on its very first launch, even
    /// on the default `-ngl 99` start.
    #[cfg(windows)]
    #[test]
    fn no_gpu_adapter_uses_small_batches_first_launch() {
        let small = small_batches_for(&hw_with(vec![]), false);
        assert!(small);
        let a = server_args(
            Path::new("m.gguf"),
            None,
            8192,
            DEFAULT_GPU_LAYERS,
            51234,
            small,
            false,
        );
        assert!(a.windows(2).any(|w| w == ["-ngl", "99"]));
        assert!(small_batch_flags(&a), "{a:?}");
    }

    /// A GPU launch whose output says it found no usable graphics chip is
    /// noticed, stored as `engine_cpu_only`, and gives every later launch
    /// small batches. Captured sample lines are fed through the same reader
    /// the real server's pipes use.
    #[tokio::test]
    async fn no_usable_gpu_log_line_is_remembered() {
        for line in NO_GPU_LINES {
            assert!(says_no_usable_gpu(line), "{line}");
            let log: DiagLog = Arc::default();
            let output = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let text = format!("{}\n{line}\nmain: server is listening\n", GPU_LINES[0]);
            read_output(
                text.as_bytes(),
                log.clone(),
                output,
                Some(flag.clone()),
                None,
            )
            .await;
            assert!(flag.load(std::sync::atomic::Ordering::SeqCst), "{line}");
            assert_eq!(log.lock().unwrap().len(), 3);
        }

        let (_d, _k, store) = crate::store::testutil::fresh();
        use crate::commands::settings::{engine_cpu_only, remember_engine_cpu_only};
        assert!(!engine_cpu_only(&store));
        remember_engine_cpu_only(&store).unwrap();
        assert!(engine_cpu_only(&store));
        // Later launches: small batches even though an adapter is listed.
        let small = small_batches_for(&hw_with(vec![igpu()]), engine_cpu_only(&store));
        let a = server_args(
            Path::new("m.gguf"),
            None,
            8192,
            DEFAULT_GPU_LAYERS,
            51234,
            small,
            false,
        );
        assert!(small_batch_flags(&a), "{a:?}");
    }

    /// A working graphics chip, integrated included, keeps the server's
    /// default batches, and its normal output is not mistaken for "no GPU".
    #[tokio::test]
    async fn working_gpu_keeps_default_batch() {
        for line in GPU_LINES {
            assert!(!says_no_usable_gpu(line), "{line}");
        }
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let text = GPU_LINES.join("\n");
        read_output(
            text.as_bytes(),
            Arc::default(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            Some(flag.clone()),
            None,
        )
        .await;
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));

        let small = small_batches_for(&hw_with(vec![igpu()]), false);
        assert!(!small);
        let a = server_args(
            Path::new("m.gguf"),
            None,
            8192,
            DEFAULT_GPU_LAYERS,
            51234,
            small,
            false,
        );
        assert!(!a.iter().any(|s| s == "-b" || s == "-ub"), "{a:?}");
    }

    /// On the processor, small batches make prompt progress arrive often.
    #[test]
    fn cpu_path_uses_small_batches() {
        let a = server_args(
            Path::new("m.gguf"),
            None,
            8192,
            CPU_ONLY_LAYERS,
            51234,
            false,
            false,
        );
        assert!(a.windows(2).any(|w| w == ["-ngl", "0"]));
        assert!(a.windows(2).any(|w| w == ["-b", "256"]), "{a:?}");
        assert!(a.windows(2).any(|w| w == ["-ub", "256"]), "{a:?}");

        // The graphics-card path keeps the server's own batch sizes.
        let g = server_args(
            Path::new("m.gguf"),
            None,
            8192,
            DEFAULT_GPU_LAYERS,
            51234,
            false,
            false,
        );
        assert!(!g.iter().any(|s| s == "-b" || s == "-ub"), "{g:?}");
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

    #[test]
    fn policy_gives_up_after_three_bad_launches_in_a_row() {
        let t0 = Instant::now();
        let mut p = RestartPolicy::default();
        p.ready(t0);
        assert!(!p.died(t0 + Duration::from_secs(5))); // 1: died soon after Ready
        assert!(!p.launch_failed()); // 2
        assert!(p.launch_failed()); // 3
    }

    #[test]
    fn policy_long_run_resets_the_count() {
        let t0 = Instant::now();
        let mut p = RestartPolicy::default();
        p.ready(t0);
        assert!(!p.died(t0 + Duration::from_secs(1))); // 1
        assert!(!p.launch_failed()); // 2
        p.ready(t0 + Duration::from_secs(2));
        // Ran 10 minutes: a good launch, so the count starts over at 0 and
        // three more failed launches are allowed before giving up.
        assert!(!p.died(t0 + Duration::from_secs(600)));
        assert!(!p.launch_failed()); // 1
        assert!(!p.launch_failed()); // 2
        assert!(p.launch_failed()); // 3
    }

    #[tokio::test]
    async fn missing_binary_says_antivirus_may_have_blocked_it() {
        let r = Supervisor::start_with_binary(
            Path::new("no-such-llama-server.exe"),
            Path::new("m.gguf"),
            None,
            2048,
            0,
            false,
        )
        .await;
        let Err(AppError::EngineBlocked(m)) = r else {
            panic!("expected EngineBlocked");
        };
        assert!(m.contains("Antivirus"));
        assert!(m.contains("try again"));
        // Plain words: no paths, commands or error codes.
        assert!(!m.contains('\\') && !m.contains("os error") && !m.contains(".exe"));
    }

    #[test]
    fn refused_or_missing_spawn_is_blocked_other_failures_are_not() {
        use std::io::{Error, ErrorKind};
        for e in [
            Error::from(ErrorKind::NotFound),
            Error::from(ErrorKind::PermissionDenied),
            Error::from_raw_os_error(5),    // access denied
            Error::from_raw_os_error(225),  // ERROR_VIRUS_INFECTED
            Error::from_raw_os_error(1260), // blocked by group policy
        ] {
            assert!(
                matches!(spawn_error(&e), AppError::EngineBlocked(_)),
                "{e:?}"
            );
        }
        assert!(matches!(
            spawn_error(&Error::from(ErrorKind::OutOfMemory)),
            AppError::EngineUnavailable(_)
        ));
    }

    #[tokio::test]
    async fn gpu_start_failure_retries_once_on_the_processor() {
        let tried = Mutex::new(vec![]);
        let r = with_cpu_fallback(|layers| {
            tried.lock().unwrap().push(layers);
            async move {
                if layers == DEFAULT_GPU_LAYERS {
                    Err(AppError::EngineUnavailable(
                        "The model closed while loading.".into(),
                    ))
                } else {
                    Ok("started")
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(r, ("started", true));
        assert_eq!(
            *tried.lock().unwrap(),
            vec![DEFAULT_GPU_LAYERS, CPU_ONLY_LAYERS]
        );
    }

    #[tokio::test]
    async fn gpu_start_success_does_not_fall_back() {
        let tried = Mutex::new(vec![]);
        let r = with_cpu_fallback(|layers| {
            tried.lock().unwrap().push(layers);
            async move { Ok::<_, AppError>(layers) }
        })
        .await
        .unwrap();
        assert_eq!(r, (DEFAULT_GPU_LAYERS, false));
        assert_eq!(tried.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn blocked_engine_is_not_retried_and_second_failure_is_reported() {
        let tried = Mutex::new(0);
        let r = with_cpu_fallback(|_| {
            *tried.lock().unwrap() += 1;
            async { Err::<(), _>(AppError::EngineBlocked(msg_engine_blocked())) }
        })
        .await;
        assert!(matches!(r, Err(AppError::EngineBlocked(_))));
        assert_eq!(*tried.lock().unwrap(), 1);

        let r = with_cpu_fallback(|layers| async move {
            Err::<(), _>(AppError::EngineUnavailable(format!("failed at {layers}")))
        })
        .await;
        assert!(matches!(r, Err(AppError::EngineUnavailable(m)) if m == "failed at 0"));
    }

    /// Antivirus kills every launch before it prints anything: one graphics
    /// launch, one processor launch, then a plain message naming antivirus.
    #[tokio::test]
    async fn silent_exits_stop_after_the_processor_try_and_name_antivirus() {
        let gpu = FakeLauncher::new(&[Plan::SilentExit, Plan::Healthy]);
        let cpu = FakeLauncher::new(&[Plan::SilentExit, Plan::Healthy]);
        let r = with_cpu_fallback(|layers| {
            let l: Arc<dyn Launcher> = if layers == CPU_ONLY_LAYERS {
                cpu.clone()
            } else {
                gpu.clone()
            };
            Supervisor::start_with_launcher(l, engine())
        })
        .await;
        let Err(AppError::EngineBlocked(m)) = r else {
            panic!("expected EngineBlocked");
        };
        assert!(m.contains("Antivirus"), "{m}");
        assert!(m.contains("try again"), "{m}");
        assert_eq!(gpu.count(), 1);
        assert_eq!(cpu.count(), 1);
    }

    #[tokio::test]
    async fn a_silent_death_after_ready_is_not_relaunched() {
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::SilentExit, Plan::Healthy]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        l.crash_latest();
        wait_for("give up", || {
            sup.engine().state() == EngineState::Unavailable
        })
        .await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(l.count(), 2);
    }

    /// The supervisor path end to end: the graphics launches exit while
    /// loading (twice, with the built-in retry), the processor launch works.
    #[tokio::test]
    async fn supervisor_falls_back_to_the_processor() {
        let gpu = FakeLauncher::new(&[Plan::ExitBeforeReady, Plan::ExitBeforeReady]);
        let cpu = FakeLauncher::new(&[Plan::Healthy]);
        let (sup, cpu_only) = with_cpu_fallback(|layers| {
            let l: Arc<dyn Launcher> = if layers == CPU_ONLY_LAYERS {
                cpu.clone()
            } else {
                gpu.clone()
            };
            Supervisor::start_with_launcher(l, engine())
        })
        .await
        .unwrap();
        assert!(cpu_only);
        assert_eq!(gpu.count(), 2);
        assert_eq!(cpu.count(), 1);
        assert_eq!(sup.engine().state(), EngineState::Ready);
    }

    // ---- fake launcher ----

    #[derive(Clone, Copy)]
    enum Plan {
        Healthy,
        ExitBeforeReady,
        /// Exits before ready without printing anything (antivirus kill).
        SilentExit,
        /// Healthy only once the test opens the gate.
        Gated,
    }

    #[derive(Default)]
    struct ProcState {
        exited: AtomicBool,
        killed: AtomicBool,
    }

    struct FakeProc(Arc<ProcState>, bool);

    impl Proc for FakeProc {
        fn pid(&self) -> Option<u32> {
            Some(1)
        }
        fn exit_status(&mut self) -> Option<String> {
            self.0
                .exited
                .load(Ordering::SeqCst)
                .then(|| "exit code: 1".into())
        }
        fn kill(&mut self) {
            self.0.killed.store(true, Ordering::SeqCst);
            self.0.exited.store(true, Ordering::SeqCst);
        }
        fn had_output(&self) -> bool {
            self.1
        }
    }

    struct FakeLauncher {
        plans: Mutex<VecDeque<Plan>>,
        spawned: Mutex<Vec<(Plan, Arc<ProcState>)>>,
        gate: AtomicBool,
    }

    impl FakeLauncher {
        fn new(plans: &[Plan]) -> Arc<Self> {
            Arc::new(Self {
                plans: Mutex::new(plans.iter().copied().collect()),
                spawned: Mutex::new(vec![]),
                gate: AtomicBool::new(false),
            })
        }
        fn count(&self) -> usize {
            self.spawned.lock().unwrap().len()
        }
        fn proc(&self, i: usize) -> Arc<ProcState> {
            self.spawned.lock().unwrap()[i].1.clone()
        }
        /// Simulates the newest server crashing.
        fn crash_latest(&self) {
            let s = self.spawned.lock().unwrap();
            s.last().unwrap().1.exited.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl Launcher for FakeLauncher {
        fn spawn(&self, _port: u16, _log: &DiagLog) -> Result<Box<dyn Proc>> {
            let plan = self
                .plans
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Plan::Healthy);
            let st = Arc::new(ProcState::default());
            self.spawned.lock().unwrap().push((plan, st.clone()));
            Ok(Box::new(FakeProc(st, !matches!(plan, Plan::SilentExit))))
        }
        async fn healthy(&self, _engine: &LlamaEngine) -> bool {
            let s = self.spawned.lock().unwrap();
            let (plan, st) = s.last().unwrap();
            match plan {
                Plan::Healthy => true,
                Plan::ExitBeforeReady | Plan::SilentExit => {
                    st.exited.store(true, Ordering::SeqCst);
                    false
                }
                Plan::Gated => self.gate.load(Ordering::SeqCst),
            }
        }
    }

    fn engine() -> LlamaEngine {
        LlamaEngine::new(0, "k".into(), 2048)
    }

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn restarts_after_a_crash() {
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::Healthy]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        l.crash_latest();
        wait_for("restart", || {
            l.count() == 2 && sup.engine().state() == EngineState::Ready
        })
        .await;
    }

    #[tokio::test]
    async fn crash_loop_gives_up_after_three_quick_deaths() {
        let l = FakeLauncher::new(&[]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        for n in 2..=3 {
            l.crash_latest();
            wait_for("restart", || {
                l.count() == n && sup.engine().state() == EngineState::Ready
            })
            .await;
        }
        l.crash_latest();
        wait_for("give up", || {
            sup.engine().state() == EngineState::Unavailable
        })
        .await;
        assert_eq!(l.count(), 3);
    }

    #[tokio::test]
    async fn failed_relaunches_give_up() {
        let l = FakeLauncher::new(&[
            Plan::Healthy,
            Plan::ExitBeforeReady,
            Plan::ExitBeforeReady,
            Plan::ExitBeforeReady,
            Plan::ExitBeforeReady,
        ]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        l.crash_latest();
        wait_for("give up", || {
            sup.engine().state() == EngineState::Unavailable
        })
        .await;
        // Quick death (1) + two failed launches (2, 3) = give up; never a 4th spawn.
        assert_eq!(l.count(), 3);
        assert!(matches!(
            sup.engine().count_tokens("hi").await,
            Err(AppError::EngineUnavailable(_))
        ));
    }

    #[tokio::test]
    async fn initial_start_retries_once_on_early_exit() {
        let l = FakeLauncher::new(&[Plan::ExitBeforeReady, Plan::Healthy]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        assert_eq!(l.count(), 2);
        assert_eq!(sup.engine().state(), EngineState::Ready);

        let l = FakeLauncher::new(&[Plan::ExitBeforeReady, Plan::ExitBeforeReady, Plan::Healthy]);
        let r = Supervisor::start_with_launcher(l.clone(), engine()).await;
        assert!(matches!(r, Err(AppError::EngineUnavailable(_))));
        assert_eq!(l.count(), 2);
    }

    #[tokio::test]
    async fn stop_during_restart_kills_new_child_and_stays_unavailable() {
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::Gated]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        l.crash_latest();
        wait_for("restart spawn", || l.count() == 2).await;
        sup.stop();
        l.gate.store(true, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(sup.engine().state(), EngineState::Unavailable);
        assert!(l.proc(1).killed.load(Ordering::SeqCst));
        assert_eq!(l.count(), 2);
        assert!(sup.child_pid().is_none());
    }

    #[test]
    fn server_args_ask_for_one_slot() {
        let a = server_args(Path::new("m.gguf"), None, 8192, 99, 51234, false, false);
        assert!(a.windows(2).any(|w| w == ["-np", "1"]), "{a:?}");
    }

    /// A reply that went silent on a live server: the watcher kills the
    /// stuck server and starts a new one.
    #[tokio::test]
    async fn a_reported_hang_restarts_the_server() {
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::Healthy]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        sup.engine().report_hang();
        wait_for("restart", || {
            l.count() == 2 && sup.engine().state() == EngineState::Ready
        })
        .await;
        assert!(l.proc(0).killed.load(Ordering::SeqCst));
        assert!(!l.proc(1).killed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn giving_up_is_announced_with_its_reason() {
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::ExitBeforeReady, Plan::ExitBeforeReady]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        l.crash_latest();
        let gave_up = tokio::time::timeout(Duration::from_secs(10), sup.gave_up_or_stopped())
            .await
            .unwrap();
        assert!(gave_up);
        assert!(matches!(sup.give_up_error(), AppError::EngineUnavailable(m) if m == MSG_GAVE_UP));

        // A silent death (antivirus) names antivirus.
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::SilentExit]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        l.crash_latest();
        assert!(sup.gave_up_or_stopped().await);
        assert!(matches!(sup.give_up_error(), AppError::EngineBlocked(_)));
    }

    #[tokio::test]
    async fn stopping_is_not_giving_up() {
        let l = FakeLauncher::new(&[Plan::Healthy]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        assert!(sup.stop_and_wait(Duration::from_secs(1)));
        assert!(l.proc(0).killed.load(Ordering::SeqCst));
        assert!(!sup.gave_up_or_stopped().await);
        // Nothing left to stop.
        assert!(sup.stop_and_wait(Duration::from_millis(10)));
    }

    /// Spawns a real sleeping helper (ping on the loopback address for about
    /// a minute) in place of llama-server.
    #[cfg(windows)]
    struct SleeperLauncher;

    #[cfg(windows)]
    #[async_trait]
    impl Launcher for SleeperLauncher {
        fn spawn(&self, _port: u16, _log: &DiagLog) -> Result<Box<dyn Proc>> {
            let child = Command::new("ping")
                .args(["-n", "60", "127.0.0.1"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            Ok(Box::new(child))
        }
        async fn healthy(&self, _engine: &LlamaEngine) -> bool {
            true
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stop_and_wait_ends_a_real_child_process() {
        let sup = Supervisor::start_with_launcher(Arc::new(SleeperLauncher), engine())
            .await
            .unwrap();
        let pid = sup.child_pid().unwrap();
        assert!(sup.stop_and_wait(Duration::from_secs(5)));
        assert!(sup.child_pid().is_none());
        // The process is gone: Windows no longer lists it.
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&out.stdout);
        assert!(!listed.contains(&pid.to_string()), "{listed}");
    }

    /// A started supervisor on a fake server, and a check that its process
    /// was killed. For tests elsewhere in the crate.
    pub(crate) async fn running_supervisor() -> (Supervisor, impl Fn() -> bool) {
        let l = FakeLauncher::new(&[Plan::Healthy]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        (sup, move || l.proc(0).killed.load(Ordering::SeqCst))
    }

    /// A started supervisor whose server dies for good once `crash` is
    /// called (every restart fails). For tests elsewhere in the crate.
    pub(crate) async fn supervisor_that_will_give_up() -> (Supervisor, impl Fn()) {
        let l = FakeLauncher::new(&[Plan::Healthy, Plan::ExitBeforeReady, Plan::ExitBeforeReady]);
        let sup = Supervisor::start_with_launcher(l.clone(), engine())
            .await
            .unwrap();
        (sup, move || l.crash_latest())
    }

    fn nvidia() -> crate::hardware::GpuInfo {
        crate::hardware::GpuInfo {
            name: "NVIDIA GeForce RTX 3060".into(),
            vendor: crate::hardware::GpuVendor::Nvidia,
            dedicated_vram_bytes: 12 << 30,
            shared_bytes: 8 << 30,
            integrated: false,
        }
    }

    #[test]
    fn cuda_not_used_without_nvidia() {
        let (bin, kind) = choose_binary(
            Path::new("bundled.exe"),
            Some(Path::new("cuda.exe")),
            &hw_with(vec![igpu()]),
            false,
        );
        assert_eq!(
            (bin.as_path(), kind),
            (Path::new("bundled.exe"), EngineKind::Standard)
        );
        // Not installed: the bundled one even with an NVIDIA card.
        let (_, kind) = choose_binary(
            Path::new("bundled.exe"),
            None,
            &hw_with(vec![nvidia()]),
            false,
        );
        assert_eq!(kind, EngineKind::Standard);
    }

    #[test]
    fn cuda_chosen_when_installed_with_nvidia() {
        let hw = hw_with(vec![igpu(), nvidia()]);
        let (bin, kind) = choose_binary(
            Path::new("bundled.exe"),
            Some(Path::new("cuda.exe")),
            &hw,
            false,
        );
        assert_eq!(
            (bin.as_path(), kind),
            (Path::new("cuda.exe"), EngineKind::Cuda)
        );
        // Failed here before: never again until the person asks.
        let (_, kind) = choose_binary(
            Path::new("bundled.exe"),
            Some(Path::new("cuda.exe")),
            &hw,
            true,
        );
        assert_eq!(kind, EngineKind::Standard);
    }

    #[tokio::test]
    async fn cuda_failure_falls_back_and_is_remembered() {
        let (_d, _k, store) = crate::store::testutil::fresh();
        let cuda_tries = std::sync::atomic::AtomicU32::new(0);
        let standard_layers = std::sync::Mutex::new(Vec::new());
        let r = with_cuda_fallback(
            true,
            |_| {
                cuda_tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { Err::<u8, _>(AppError::EngineUnavailable("exited at once".into())) }
            },
            |layers| {
                standard_layers.lock().unwrap().push(layers);
                async { Ok(7u8) }
            },
            |_| crate::commands::settings::remember_engine_cuda_failed(&store).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(r, (7, false, EngineKind::Standard));
        assert_eq!(cuda_tries.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(*standard_layers.lock().unwrap(), vec![DEFAULT_GPU_LAYERS]);
        assert!(crate::commands::settings::engine_cuda_failed(&store));
        // The next launch chooses the bundled build.
        let (_, kind) = choose_binary(
            Path::new("bundled.exe"),
            Some(Path::new("cuda.exe")),
            &hw_with(vec![nvidia()]),
            crate::commands::settings::engine_cuda_failed(&store),
        );
        assert_eq!(kind, EngineKind::Standard);

        // A CUDA start that works is used as is, and a cancel is not a failure.
        let ok = with_cuda_fallback(
            true,
            |_| async { Ok(1u8) },
            |_| async { Ok(2u8) },
            |_| panic!("not a failure"),
        )
        .await
        .unwrap();
        assert_eq!(ok, (1, false, EngineKind::Cuda));
        let cancelled = with_cuda_fallback(
            true,
            |_| async { Err::<u8, _>(AppError::Cancelled) },
            |_| async { Ok(2u8) },
            |_| panic!("not a failure"),
        )
        .await;
        assert!(matches!(cancelled, Err(AppError::Cancelled)));
    }

    #[tokio::test]
    async fn gpu_offload_clears_cpu_only() {
        assert!(says_gpu_offload(
            "load_tensors: offloaded 29/29 layers to GPU"
        ));
        assert!(says_gpu_offload(
            "load_tensors: offloaded 10/29 layers to GPU"
        ));
        assert!(!says_gpu_offload(
            "load_tensors: offloaded 0/29 layers to GPU"
        ));
        assert!(!says_gpu_offload(
            "load_tensors: CPU_Mapped model buffer size = 308 MiB"
        ));
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let text = GPU_LINES.join("\n");
        read_output(
            text.as_bytes(),
            Arc::default(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            None,
            Some(flag.clone()),
        )
        .await;
        assert!(flag.load(std::sync::atomic::Ordering::SeqCst));

        let (_d, _k, store) = crate::store::testutil::fresh();
        use crate::commands::settings::{
            engine_cpu_only, forget_engine_cpu_only, remember_engine_cpu_only,
        };
        remember_engine_cpu_only(&store).unwrap();
        forget_engine_cpu_only(&store).unwrap();
        assert!(!engine_cpu_only(&store));
    }
}
