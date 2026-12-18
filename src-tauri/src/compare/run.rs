//! Running a blind comparison: the two models answer the same prompt one
//! after the other, through the one local engine.
//!
//! - `CompareRun::start` claims `COMPARE_SLOT` (only one comparison runs at a
//!   time), takes the engine for the first side (loading its model if
//!   needed) and checks the prompt fits it, then streams the sides in a task.
//!   A prompt that cannot fit is refused before anything is stored.
//! - Each side is set `Running`, then `Done` (whole answer stored) or
//!   `Failed` (the answer so far stored). The answer is saved at least every
//!   `SAVE_EVERY` while it is written. The first failure or stop ends the
//!   run; the sides after it keep their status (a new side stays `Pending`).
//! - Stopping goes through the slot: `CompareRun::cancel`, or
//!   `ActiveStreams::stop_slot(COMPARE_SLOT)` from a command that kept no
//!   handle. The slot is freed on every exit path (its guard drops).
//!
//! Blind: no event, error or log line names a model or carries its id. A
//! message that would (an engine error quoting a model file, say) is replaced
//! by `MSG_SIDE_FAILED`.

use crate::chat::memory;
use crate::chat::service::{
    ActiveStreams, COMPARE_SLOT, REPLY_TEMPERATURE, REPLY_TOP_P, StreamGuard, reply_max_tokens,
};
use crate::engine::router::EngineRouter;
use crate::engine::{ChatMessage, ChatRequest, Engine, MSG_INTERRUPTED, Role, StreamEvent};
use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::compare::{self, CompareId, Session, Side, SideStatus};
use crate::store::{models, presets};
use serde::Serialize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// A second comparison started while one runs.
pub const MSG_ALREADY_RUNNING: &str = "A comparison is already running.";
/// A side stopped by the person; the answer so far is kept.
pub const MSG_STOPPED: &str = "Stopped. The answer so far is kept.";
/// A side failed with a message that would have named a model.
pub const MSG_SIDE_FAILED: &str = "This answer could not be finished. Try again.";
/// `start` with no side to run.
pub const MSG_NO_SIDES: &str = "Pick an answer to write first.";
/// `start` with a side that is already finished: a whole answer is never
/// replaced by a new one (or by a partial one).
pub const MSG_SIDE_DONE: &str = "That answer is already finished, so it cannot be written again.";
/// How often an answer being written is saved: a crash loses at most this.
pub const SAVE_EVERY: Duration = Duration::from_secs(2);

/// What a `CompareStream` event reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum CompareStreamKind {
    /// The side's model is being loaded (sent before a side whose model is
    /// not the loaded one).
    Loading,
    /// `text` is the next piece of the side's answer.
    Token,
    /// The side's answer is complete.
    Done,
    /// The side failed or was stopped; `text` is a plain sentence. The
    /// answer so far is kept.
    Error,
}

/// Payload of the comparison stream event. Never names a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareStream {
    pub session: CompareId,
    pub side: Side,
    pub kind: CompareStreamKind,
    pub text: Option<String>,
}

/// Where events go: the Tauri emitter in the app, a collector in tests.
pub type Sink = Arc<dyn Fn(CompareStream) + Send + Sync>;

/// What a run needs.
#[derive(Clone)]
pub struct RunCtx {
    pub store: Arc<Store>,
    pub router: EngineRouter,
    pub streams: Arc<ActiveStreams>,
    pub sink: Sink,
}

/// Claims `COMPARE_SLOT` now. A comparison already running (or one being
/// started) is refused with `busy` as a plain message, so a second caller
/// learns it lost before it writes anything.
pub fn reserve_slot(streams: &Arc<ActiveStreams>, busy: &str) -> Result<StreamGuard> {
    streams.reserve(COMPARE_SLOT).map_err(|e| match e {
        AppError::Busy => AppError::Invalid(busy.to_string()),
        other => other,
    })
}

/// A started comparison. Dropping it does not stop it.
pub struct CompareRun {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

impl CompareRun {
    /// Claims `COMPARE_SLOT` (refused with `MSG_ALREADY_RUNNING` while
    /// another comparison runs), takes the engine for the first of `sides`
    /// and checks the prompt fits it, then writes the sides in that order in
    /// a task. Refused before anything is stored when the session already
    /// has its vote, when any of `sides` is already `Done` (`MSG_SIDE_DONE`:
    /// a whole answer is never replaced), when the first side's model cannot
    /// be used, or when the prompt cannot fit it (`AppError::TooBig`).
    /// Errors never name a model.
    pub async fn start(ctx: RunCtx, id: CompareId, sides: Vec<Side>) -> Result<CompareRun> {
        if sides.is_empty() {
            return Err(AppError::Invalid(MSG_NO_SIDES.into()));
        }
        let guard = reserve_slot(&ctx.streams, MSG_ALREADY_RUNNING)?;
        Self::start_reserved(ctx, id, sides, guard).await
    }

    /// `start` for a caller that already holds `COMPARE_SLOT` (from
    /// `reserve_slot`), so the busy check and the claim are one step. The
    /// guard is released on every error and when the run ends.
    pub async fn start_reserved(
        ctx: RunCtx,
        id: CompareId,
        sides: Vec<Side>,
        guard: StreamGuard,
    ) -> Result<CompareRun> {
        if sides.is_empty() {
            return Err(AppError::Invalid(MSG_NO_SIDES.into()));
        }
        let session = compare::get_session(&ctx.store, id)?;
        if session.vote.is_some() {
            return Err(AppError::Failed(compare::MSG_PICKED.into()));
        }
        if sides
            .iter()
            .any(|s| status_of(&session, *s) == SideStatus::Done)
        {
            return Err(AppError::Invalid(MSG_SIDE_DONE.into()));
        }
        let cancel = guard.cancel.clone();
        let first = prepare_side(&ctx, &session, sides[0], &cancel)
            .await
            .map_err(|e| blind_error(&ctx.store, &session, e))?;
        let task = tokio::spawn(run_sides(ctx, session, sides, first, guard));
        Ok(CompareRun { cancel, task })
    }

    /// Asks the run to stop (the same as `stop_slot(COMPARE_SLOT)`).
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Waits until the run has ended and freed the slot.
    pub async fn finished(self) {
        let _ = self.task.await;
    }
}

/// The engine and request for one side.
struct Prepared {
    engine: Arc<dyn Engine>,
    request: ChatRequest,
}

/// How a side ended.
enum SideEnd {
    Done,
    /// Failed or stopped; the run goes no further.
    Stopped,
}

fn model_of(session: &Session, side: Side) -> i64 {
    match side {
        Side::A => session.model_a,
        Side::B => session.model_b,
    }
}

fn status_of(session: &Session, side: Side) -> SideStatus {
    match side {
        Side::A => session.status_a,
        Side::B => session.status_b,
    }
}

fn emit(
    ctx: &RunCtx,
    session: &Session,
    side: Side,
    kind: CompareStreamKind,
    text: Option<String>,
) {
    (ctx.sink)(CompareStream {
        session: session.id,
        side,
        kind,
        text,
    });
}

/// Words that would tell which model wrote a side: both names as the
/// session saw them, and each model's file and repo.
fn tells(store: &Store, session: &Session) -> Vec<String> {
    let mut out = vec![session.name_a.clone(), session.name_b.clone()];
    for id in [session.model_a, session.model_b] {
        if let Ok(m) = models::get(store, id) {
            let stem = std::path::Path::new(&m.file)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned());
            out.extend([m.file, m.repo, m.path]);
            out.extend(stem);
        }
    }
    out.into_iter()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| t.len() >= 3)
        .collect()
}

/// `msg`, or `MSG_SIDE_FAILED` when it would name either model.
fn blind_text(store: &Store, session: &Session, msg: String) -> String {
    let lower = msg.to_lowercase();
    if msg.trim().is_empty() || tells(store, session).iter().any(|t| lower.contains(t)) {
        MSG_SIDE_FAILED.to_string()
    } else {
        msg
    }
}

/// `e`, or a plain failure when its message would name either model.
fn blind_error(store: &Store, session: &Session, e: AppError) -> AppError {
    let msg = e.to_string();
    if blind_text(store, session, msg.clone()) == msg {
        e
    } else {
        AppError::Failed(MSG_SIDE_FAILED.into())
    }
}

/// The request for `prompt` on `engine`: the default preset's system prompt
/// (only if it has one), then the prompt; its sampling; the longest answer
/// the room allows, capped by the preset as on a page. `TooBig` when the
/// prompt cannot fit the engine's memory.
async fn build_request(store: &Store, engine: &dyn Engine, prompt: &str) -> Result<ChatRequest> {
    let preset = presets::default_preset(store)?;
    let mut messages = Vec::with_capacity(2);
    if !preset.system_prompt.trim().is_empty() {
        messages.push(ChatMessage::new(Role::System, preset.system_prompt.clone()));
    }
    messages.push(ChatMessage::new(Role::User, prompt));
    let context = engine.context_size();
    let prompt_tokens = engine.count_chat_tokens(&messages).await?;
    let available = context.saturating_sub(memory::reply_reserve(context));
    if prompt_tokens > available {
        return Err(AppError::TooBig {
            needed: prompt_tokens,
            available,
        });
    }
    let max_tokens = reply_max_tokens(context, prompt_tokens);
    let max_tokens = preset
        .max_tokens
        .map_or(max_tokens, |m| m.min(max_tokens).max(16));
    Ok(ChatRequest {
        messages,
        max_tokens,
        temperature: preset.temperature.unwrap_or(REPLY_TEMPERATURE),
        top_p: preset.top_p.unwrap_or(REPLY_TOP_P),
        top_k: preset.top_k,
        min_p: preset.min_p,
        repeat_penalty: preset.repeat_penalty,
        thinking_budget: None,
        tools: None,
    })
}

/// Takes the engine for `side` (sending `Loading` first when its model is
/// not the loaded one) and builds its request. Stores nothing.
async fn prepare_side(
    ctx: &RunCtx,
    session: &Session,
    side: Side,
    cancel: &CancellationToken,
) -> Result<Prepared> {
    let model = model_of(session, side);
    let loaded = match ctx.router.loaded_model() {
        Some(m) => m == model,
        // Nothing loaded, or the pinned dev model (which answers everything).
        None => ctx.router.current().is_some(),
    };
    if !loaded {
        emit(ctx, session, side, CompareStreamKind::Loading, None);
    }
    let engine = ctx
        .router
        .engine_for_model(&ctx.store, model, COMPARE_SLOT)
        .await?;
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    let request = build_request(&ctx.store, &*engine, &session.prompt).await?;
    Ok(Prepared { engine, request })
}

/// Saves `side`'s status and text; a failure is logged (session and side
/// only, never a model) and the run goes on.
fn save(ctx: &RunCtx, session: &Session, side: Side, status: SideStatus, answer: &str) -> bool {
    match compare::set_side(&ctx.store, session.id, side, status, Some(answer)) {
        Ok(()) => true,
        Err(_) => {
            crate::log_error!(
                "could not save comparison {} side {:?} as {}",
                session.id.0,
                side,
                status.as_str()
            );
            false
        }
    }
}

/// Streams one side: `Running`, tokens (saved every `SAVE_EVERY`), then
/// `Done` with the whole answer or `Failed` with the answer so far.
async fn stream_side(
    ctx: &RunCtx,
    session: &Session,
    side: Side,
    prepared: Prepared,
    cancel: &CancellationToken,
) -> SideEnd {
    if !save(ctx, session, side, SideStatus::Running, "") {
        emit(
            ctx,
            session,
            side,
            CompareStreamKind::Error,
            Some(MSG_SIDE_FAILED.into()),
        );
        return SideEnd::Stopped;
    }
    let (tx, mut rx) = mpsc::channel(64);
    let run = prepared.engine.stream(prepared.request, tx, cancel.clone());
    let consume = async {
        let mut content = String::new();
        let mut done = false;
        let mut failure: Option<String> = None;
        let mut last_save = Instant::now();
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::Token(t) => {
                    content.push_str(&t);
                    emit(ctx, session, side, CompareStreamKind::Token, Some(t));
                    if last_save.elapsed() >= SAVE_EVERY {
                        save(ctx, session, side, SideStatus::Running, &content);
                        last_save = Instant::now();
                    }
                }
                StreamEvent::Done { .. } => done = true,
                StreamEvent::Error(m) => failure = Some(m),
                StreamEvent::Thinking(_) => {}
                StreamEvent::ToolCalls(_) => {}
            }
        }
        (content, done, failure)
    };
    let (res, (content, done, failure)) = tokio::join!(run, consume);

    if done {
        if save(ctx, session, side, SideStatus::Done, &content) {
            emit(ctx, session, side, CompareStreamKind::Done, None);
            return SideEnd::Done;
        }
        // Not saved as done: say so rather than offer a vote that is refused.
        save(ctx, session, side, SideStatus::Failed, &content);
        emit(
            ctx,
            session,
            side,
            CompareStreamKind::Error,
            Some(MSG_SIDE_FAILED.into()),
        );
        return SideEnd::Stopped;
    }
    let msg = if cancel.is_cancelled() {
        MSG_STOPPED.to_string()
    } else {
        let raw = failure
            .or_else(|| res.err().map(|e| e.to_string()))
            .unwrap_or_else(|| MSG_INTERRUPTED.to_string());
        blind_text(&ctx.store, session, raw)
    };
    save(ctx, session, side, SideStatus::Failed, &content);
    crate::log_warn!(
        "comparison {} side {:?} ended before its answer was finished",
        session.id.0,
        side
    );
    emit(ctx, session, side, CompareStreamKind::Error, Some(msg));
    SideEnd::Stopped
}

/// Writes `sides` in order; the first is already prepared. Ends at the
/// first failure or stop. `guard` frees the slot when this returns.
async fn run_sides(
    ctx: RunCtx,
    session: Session,
    sides: Vec<Side>,
    first: Prepared,
    guard: StreamGuard,
) {
    let cancel = guard.cancel.clone();
    let mut first = Some(first);
    for side in sides {
        let prepared = match first.take() {
            Some(p) => Ok(p),
            None if cancel.is_cancelled() => break,
            None => prepare_side(&ctx, &session, side, &cancel).await,
        };
        let prepared = match prepared {
            Ok(p) => p,
            Err(e) => {
                // Nothing was written for this side yet: keep its old text.
                let msg = if cancel.is_cancelled() {
                    MSG_STOPPED.to_string()
                } else {
                    blind_text(&ctx.store, &session, e.to_string())
                };
                if compare::set_side(&ctx.store, session.id, side, SideStatus::Failed, None)
                    .is_err()
                {
                    crate::log_error!(
                        "could not save comparison {} side {:?} as failed",
                        session.id.0,
                        side
                    );
                }
                crate::log_warn!(
                    "comparison {} side {:?} could not start",
                    session.id.0,
                    side
                );
                emit(&ctx, &session, side, CompareStreamKind::Error, Some(msg));
                break;
            }
        };
        match stream_side(&ctx, &session, side, prepared, &cancel).await {
            SideEnd::Done => {}
            SideEnd::Stopped => break,
        }
    }
    drop(guard);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engine::FakeEngine;
    use crate::engine::router::{EngineLauncher, LaunchSpec, Launched, RunningEngine};
    use crate::store::compare::{Verdict, cast_vote, create_session, get_session};
    use crate::store::models::{InstalledModel, register_installed};
    use crate::store::testutil::fresh;
    use async_trait::async_trait;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeRunning {
        engine: Arc<dyn Engine>,
        live: Arc<AtomicUsize>,
        stopped: CancellationToken,
    }

    #[async_trait]
    impl RunningEngine for FakeRunning {
        fn engine(&self) -> Arc<dyn Engine> {
            self.engine.clone()
        }
        fn stop(&self) {
            if !self.stopped.is_cancelled() {
                self.live.fetch_sub(1, Ordering::SeqCst);
            }
            self.stopped.cancel();
        }
        fn stop_and_wait(&self, _within: Duration) -> bool {
            self.stop();
            true
        }
        async fn gave_up(&self) -> Option<AppError> {
            self.stopped.cancelled().await;
            None
        }
    }

    /// One `FakeEngine` per model; remembers each launch and how many
    /// engines were still running when it started.
    #[derive(Default)]
    pub(crate) struct Launcher {
        engines: Mutex<HashMap<i64, FakeEngine>>,
        launches: Mutex<Vec<(i64, usize)>>,
        live: Arc<AtomicUsize>,
    }

    impl Launcher {
        pub(crate) fn engine(&self, model: i64) -> FakeEngine {
            self.engines
                .lock()
                .unwrap()
                .entry(model)
                .or_insert_with(|| FakeEngine::new(4096))
                .clone()
        }
        pub(crate) fn set_engine(&self, model: i64, e: FakeEngine) {
            self.engines.lock().unwrap().insert(model, e);
        }
        fn models(&self) -> Vec<i64> {
            self.launches.lock().unwrap().iter().map(|l| l.0).collect()
        }
        fn overlapped(&self) -> bool {
            self.launches.lock().unwrap().iter().any(|l| l.1 > 0)
        }
    }

    #[async_trait]
    impl EngineLauncher for Launcher {
        async fn launch(&self, spec: &LaunchSpec) -> Result<Launched> {
            let live = self.live.fetch_add(1, Ordering::SeqCst);
            self.launches
                .lock()
                .unwrap()
                .push((spec.key.model_id, live));
            Ok(Launched {
                running: Arc::new(FakeRunning {
                    engine: Arc::new(self.engine(spec.key.model_id)),
                    live: self.live.clone(),
                    stopped: CancellationToken::new(),
                }),
                cpu_only: false,
            })
        }
    }

    pub(crate) struct Rig {
        _d: tempfile::TempDir,
        _k: crate::store::key::MemoryKeySource,
        pub(crate) ctx: RunCtx,
        pub(crate) launcher: Arc<Launcher>,
        pub(crate) events: Arc<Mutex<Vec<CompareStream>>>,
        pub(crate) a: i64,
        pub(crate) b: i64,
    }

    pub(crate) const NAME_A: &str = "Zebra-9B";
    pub(crate) const NAME_B: &str = "Quokka-4B";

    pub(crate) fn install(store: &Store, dir: &std::path::Path, name: &str) -> i64 {
        std::fs::create_dir_all(dir).unwrap();
        let file = format!("{name}.gguf");
        let path = dir.join(&file);
        std::fs::write(&path, b"model").unwrap();
        register_installed(
            store,
            InstalledModel {
                id: 0,
                source: "huggingface".into(),
                repo: format!("org/{name}"),
                file,
                quant: None,
                size_bytes: 5,
                license: None,
                path: path.to_string_lossy().into_owned(),
                sha256: "ab".into(),
                installed_at: 0,
                last_used: None,
            },
        )
        .unwrap()
    }

    pub(crate) fn rig() -> Rig {
        let (d, k, store) = fresh();
        let dir = d.path().join("models");
        let a = install(&store, &dir, NAME_A);
        let b = install(&store, &dir, NAME_B);
        let streams = Arc::new(ActiveStreams::default());
        let slot = Arc::new(crate::commands::first_run::EngineSlot::default());
        let router = EngineRouter::new(streams.clone(), slot);
        let launcher = Arc::new(Launcher::default());
        router.set_launcher(launcher.clone());
        let events: Arc<Mutex<Vec<CompareStream>>> = Arc::default();
        let sink_events = events.clone();
        let sink: Sink = Arc::new(move |e| sink_events.lock().unwrap().push(e));
        Rig {
            _d: d,
            _k: k,
            ctx: RunCtx {
                store: Arc::new(store),
                router,
                streams,
                sink,
            },
            launcher,
            events,
            a,
            b,
        }
    }

    impl Rig {
        pub(crate) fn session(&self, prompt: &str) -> CompareId {
            create_session(&self.ctx.store, prompt, (self.a, NAME_A), (self.b, NAME_B)).unwrap()
        }
        pub(crate) fn get(&self, id: CompareId) -> Session {
            get_session(&self.ctx.store, id).unwrap()
        }
        pub(crate) fn events(&self) -> Vec<CompareStream> {
            self.events.lock().unwrap().clone()
        }
        /// (side, kind) of every event, tokens folded into one entry per run.
        fn shape(&self) -> Vec<(Side, CompareStreamKind)> {
            let mut out: Vec<(Side, CompareStreamKind)> = Vec::new();
            for e in self.events() {
                if e.kind == CompareStreamKind::Token
                    && out.last() == Some(&(e.side, CompareStreamKind::Token))
                {
                    continue;
                }
                out.push((e.side, e.kind));
            }
            out
        }
        pub(crate) async fn run(&self, id: CompareId, sides: Vec<Side>) {
            CompareRun::start(self.ctx.clone(), id, sides)
                .await
                .unwrap()
                .finished()
                .await;
        }
        pub(crate) async fn wait_for_token(&self) {
            for _ in 0..500 {
                if self
                    .events()
                    .iter()
                    .any(|e| e.kind == CompareStreamKind::Token)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            panic!("no token arrived");
        }
    }

    pub(crate) fn long_reply(words: usize) -> String {
        (0..words)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[tokio::test]
    async fn runs_a_then_b_and_stores_both() {
        let r = rig();
        r.launcher.engine(r.a).push_reply("blue light scatters");
        r.launcher.engine(r.b).push_reply("because of air");
        let id = r.session("Why is the sky blue?");
        r.run(id, vec![Side::A, Side::B]).await;

        use CompareStreamKind::*;
        assert_eq!(
            r.shape(),
            vec![
                (Side::A, Loading),
                (Side::A, Token),
                (Side::A, Done),
                (Side::B, Loading),
                (Side::B, Token),
                (Side::B, Done),
            ]
        );
        let tokens_a: String = r
            .events()
            .iter()
            .filter(|e| e.side == Side::A && e.kind == Token)
            .filter_map(|e| e.text.clone())
            .collect();
        assert_eq!(tokens_a, "blue light scatters");
        assert!(r.events().iter().all(|e| e.session == id));
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Done, SideStatus::Done)
        );
        assert_eq!(s.answer_a, "blue light scatters");
        assert_eq!(s.answer_b, "because of air");
        // The request: the preset's system prompt, then the prompt.
        let req = &r.launcher.engine(r.a).requests()[0];
        let last = req.messages.last().unwrap();
        assert_eq!(
            (last.role, last.content.as_str()),
            (Role::User, "Why is the sky blue?")
        );
        let preset = presets::default_preset(&r.ctx.store).unwrap();
        if !preset.system_prompt.trim().is_empty() {
            assert_eq!(req.messages[0].role, Role::System);
            assert_eq!(req.messages[0].content, preset.system_prompt);
        }
        assert!(req.max_tokens >= 16);
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn failed_side_keeps_partial_and_blocks_vote() {
        let r = rig();
        r.launcher.engine(r.a).push_reply("whole answer");
        r.launcher.engine(r.b).push_script(vec![
            StreamEvent::Token("half".into()),
            StreamEvent::Token(" an".into()),
            StreamEvent::Error(MSG_INTERRUPTED.into()),
        ]);
        let id = r.session("p");
        r.run(id, vec![Side::A, Side::B]).await;

        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Done, SideStatus::Failed)
        );
        assert_eq!(s.answer_b, "half an");
        let last = r.events().last().cloned().unwrap();
        assert_eq!(
            (last.side, last.kind, last.text.as_deref()),
            (Side::B, CompareStreamKind::Error, Some(MSG_INTERRUPTED))
        );
        assert!(cast_vote(&r.ctx.store, id, Verdict::A).is_err());
        assert!(r.ctx.streams.is_idle());

        // Run B again: A's answer is not touched.
        r.launcher.engine(r.b).push_reply("full b answer");
        r.run(id, vec![Side::B]).await;
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Done, SideStatus::Done)
        );
        assert_eq!(s.answer_a, "whole answer");
        assert_eq!(s.answer_b, "full b answer");
        assert_eq!(r.launcher.engine(r.a).requests().len(), 1);
        cast_vote(&r.ctx.store, id, Verdict::B).unwrap();
        // After the vote nothing can run again.
        assert!(
            CompareRun::start(r.ctx.clone(), id, vec![Side::B])
                .await
                .is_err()
        );
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn a_done_side_is_never_run_again() {
        let r = rig();
        r.launcher.engine(r.a).push_reply("whole answer");
        r.launcher.engine(r.b).push_reply("b answer");
        let id = r.session("p");
        r.run(id, vec![Side::A, Side::B]).await;
        let before = r.get(id);
        let events_before = r.events().len();

        for sides in [
            vec![Side::A],
            vec![Side::B],
            vec![Side::B, Side::A],
            vec![Side::A, Side::B],
        ] {
            let err = CompareRun::start(r.ctx.clone(), id, sides)
                .await
                .err()
                .unwrap();
            assert_eq!(err.to_string(), MSG_SIDE_DONE);
        }
        // Nothing changed, nothing was sent, and the slot is free.
        assert_eq!(r.get(id), before);
        assert_eq!(r.events().len(), events_before);
        assert_eq!(r.launcher.engine(r.a).requests().len(), 1);
        assert!(r.ctx.streams.is_idle());

        // A side that is not Done can still be run next to a Done one.
        let half = r.session("q");
        r.launcher.engine(r.a).push_reply("a for q");
        r.run(half, vec![Side::A]).await;
        r.launcher.engine(r.b).push_reply("b for q");
        r.run(half, vec![Side::B]).await;
        assert_eq!(r.get(half).answer_a, "a for q");
        assert_eq!(r.get(half).answer_b, "b for q");
    }

    #[tokio::test]
    async fn stop_keeps_the_partial_answer_and_frees_the_slot() {
        let r = rig();
        let a = r.launcher.engine(r.a);
        a.push_reply(&long_reply(200));
        a.set_delay(Some(Duration::from_millis(10)));
        let id = r.session("p");
        let run = CompareRun::start(r.ctx.clone(), id, vec![Side::A, Side::B])
            .await
            .unwrap();
        r.wait_for_token().await;
        run.cancel();
        run.finished().await;

        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Failed, SideStatus::Pending)
        );
        assert!(s.answer_a.starts_with("w0"));
        assert!(s.answer_a.len() < long_reply(200).len());
        let last = r.events().last().cloned().unwrap();
        assert_eq!(
            (last.side, last.kind, last.text.as_deref()),
            (Side::A, CompareStreamKind::Error, Some(MSG_STOPPED))
        );
        assert!(r.events().iter().all(|e| e.side == Side::A));
        assert_eq!(r.launcher.models(), vec![r.a]);
        drop(r.ctx.streams.reserve(COMPARE_SLOT).unwrap());
    }

    #[tokio::test]
    async fn the_answer_is_saved_while_it_is_written() {
        let r = rig();
        let a = r.launcher.engine(r.a);
        a.push_reply(&long_reply(100));
        a.set_delay(Some(Duration::from_millis(50)));
        let id = r.session("p");
        let run = CompareRun::start(r.ctx.clone(), id, vec![Side::A, Side::B])
            .await
            .unwrap();
        let mut saved = String::new();
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let s = r.get(id);
            if !s.answer_a.is_empty() {
                assert_eq!(s.status_a, SideStatus::Running);
                saved = s.answer_a;
                break;
            }
        }
        assert!(saved.starts_with("w0"), "nothing saved within 4 s");
        run.cancel();
        run.finished().await;
    }

    #[tokio::test]
    async fn stop_slot_stops_a_run_with_no_handle() {
        let r = rig();
        let a = r.launcher.engine(r.a);
        a.push_reply(&long_reply(200));
        a.set_delay(Some(Duration::from_millis(10)));
        let id = r.session("p");
        let run = CompareRun::start(r.ctx.clone(), id, vec![Side::A, Side::B])
            .await
            .unwrap();
        r.wait_for_token().await;
        assert!(r.ctx.streams.stop_slot(COMPARE_SLOT));
        run.finished().await;
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Failed, SideStatus::Pending)
        );
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn a_second_comparison_while_one_runs_is_refused_plainly() {
        let r = rig();
        let a = r.launcher.engine(r.a);
        a.push_reply(&long_reply(200));
        a.set_delay(Some(Duration::from_millis(10)));
        let first = r.session("one");
        let second = r.session("two");
        let run = CompareRun::start(r.ctx.clone(), first, vec![Side::A, Side::B])
            .await
            .unwrap();
        let err = CompareRun::start(r.ctx.clone(), second, vec![Side::A, Side::B])
            .await
            .err()
            .unwrap();
        assert_eq!(err.to_string(), MSG_ALREADY_RUNNING);
        let s = r.get(second);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Pending, SideStatus::Pending)
        );
        run.cancel();
        run.finished().await;
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn events_never_contain_model_names() {
        let r = rig();
        r.launcher.engine(r.a).push_reply("an answer");
        // An engine error that quotes the model file must not reach the event.
        r.launcher.engine(r.b).push_script(vec![
            StreamEvent::Token("x".into()),
            StreamEvent::Error(format!("could not read models/{NAME_B}.gguf")),
        ]);
        let id = r.session("p");
        r.run(id, vec![Side::A, Side::B]).await;
        let events = r.events();
        assert!(!events.is_empty());
        for e in &events {
            let all = format!("{e:?} {}", serde_json::to_string(e).unwrap());
            for name in [NAME_A, NAME_B] {
                assert!(!all.contains(name), "{all}");
                assert!(!all.to_lowercase().contains(&name.to_lowercase()), "{all}");
            }
        }
        let last = events.last().unwrap();
        assert_eq!(last.text.as_deref(), Some(MSG_SIDE_FAILED));
    }

    #[tokio::test]
    async fn a_prompt_too_big_for_the_model_is_refused_before_loading() {
        let r = rig();
        r.launcher.set_engine(r.a, FakeEngine::new(64));
        let id = r.session(&long_reply(100));
        let err = CompareRun::start(r.ctx.clone(), id, vec![Side::A, Side::B])
            .await
            .err()
            .unwrap();
        assert!(matches!(err, AppError::TooBig { .. }), "{err:?}");
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Pending, SideStatus::Pending)
        );
        assert_eq!((s.answer_a.as_str(), s.answer_b.as_str()), ("", ""));
        // Nothing was streamed and the other model was never loaded.
        assert!(r.launcher.engine(r.a).requests().is_empty());
        assert_eq!(r.launcher.models(), vec![r.a]);
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn too_big_for_the_second_model_fails_that_side_plainly() {
        let r = rig();
        r.launcher.set_engine(r.b, FakeEngine::new(64));
        r.launcher.engine(r.a).push_reply("fine");
        let id = r.session(&long_reply(100));
        r.run(id, vec![Side::A, Side::B]).await;
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Done, SideStatus::Failed)
        );
        let last = r.events().last().cloned().unwrap();
        assert_eq!((last.side, last.kind), (Side::B, CompareStreamKind::Error));
        assert!(r.launcher.engine(r.b).requests().is_empty());
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn the_second_model_loads_after_the_first_finishes() {
        let r = rig();
        r.launcher.engine(r.a).push_reply("one two");
        r.launcher.engine(r.b).push_reply("three four");
        let id = r.session("p");
        r.run(id, vec![Side::A, Side::B]).await;
        assert_eq!(r.launcher.models(), vec![r.a, r.b]);
        assert!(!r.launcher.overlapped());
        let events = r.events();
        let done_a = events
            .iter()
            .position(|e| e.side == Side::A && e.kind == CompareStreamKind::Done)
            .unwrap();
        let loading_b = events
            .iter()
            .position(|e| e.side == Side::B && e.kind == CompareStreamKind::Loading)
            .unwrap();
        assert!(done_a < loading_b);
    }

    #[tokio::test]
    async fn no_loading_event_when_the_model_is_already_loaded() {
        let r = rig();
        let id = r.session("p");
        r.run(id, vec![Side::A]).await;
        r.events.lock().unwrap().clear();
        let id2 = r.session("q");
        r.run(id2, vec![Side::A]).await;
        assert!(
            r.events()
                .iter()
                .all(|e| e.kind != CompareStreamKind::Loading)
        );
        assert_eq!(r.launcher.models(), vec![r.a]);
    }
}
