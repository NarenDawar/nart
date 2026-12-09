//! Blind comparison commands and the `compare://stream` event.
//!
//! Start returns as soon as the session is saved; the two answers are then
//! written one after the other in the background and reported through
//! `compare://stream` events (see `compare::run`). Everything a person is
//! told before the vote is blind: no view, list entry, event or log line
//! names either model, or carries its id. The names come with the vote.
//!
//! The logic lives in plain functions that take the store and the stream
//! slots, so it is tested without Tauri; the commands only unwrap app state.

use crate::AppState;
use crate::catalog;
use crate::catalog::Catalog;
use crate::chat::service::{ActiveStreams, COMPARE_SLOT, StreamGuard};
use crate::compare::run::{
    CompareRun, CompareStream, CompareStreamKind, MSG_ALREADY_RUNNING, RunCtx, Sink, reserve_slot,
};
use crate::compare::{MSG_COMPARE_RUNNING, keep};
use crate::error::{AppError, Result};
use crate::library;
use crate::store::compare::{self as repo, CompareId, Session, Side, SideStatus, Verdict};
use crate::store::conversations::ConversationId;
use crate::store::{Store, models};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

impl tauri_specta::Event for CompareStream {
    const NAME: &'static str = "compare://stream";
}

/// The longest question a comparison takes.
pub const MAX_PROMPT_CHARS: usize = 20_000;
/// How much of the question a list entry shows.
const SUMMARY_PROMPT_CHARS: usize = 120;

pub const MSG_EMPTY_PROMPT: &str = "Type a question for the two models to answer.";
pub const MSG_PROMPT_TOO_LONG: &str =
    "That question is too long to compare. Shorten it to 20,000 characters or fewer.";
pub const MSG_SAME_MODEL: &str = "Choose two different models to compare.";
/// A start that was stopped (a comparison's own wording, not the page copy).
pub const MSG_START_STOPPED: &str = "Stopped. You can try again.";
/// The question does not fit one of the models. Names neither.
pub const MSG_START_TOO_BIG: &str = "This question is too long for one of the models. Delete this comparison and try a shorter one.";
/// `retry_compare` on a comparison with both answers finished.
pub const MSG_ALL_DONE: &str = "Both answers are finished already.";

// ------------------------------------------------------------------ views

/// Which model wrote which answer, and what the person picked. Present only
/// after the vote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Reveal {
    pub name_a: String,
    pub name_b: String,
    pub verdict: Verdict,
}

/// One comparison as the window shows it. No model name or id before the vote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareView {
    pub id: CompareId,
    pub prompt: String,
    pub answer_a: String,
    pub answer_b: String,
    pub status_a: SideStatus,
    pub status_b: SideStatus,
    /// Both answers are finished and no pick was made yet.
    pub can_vote: bool,
    pub reveal: Option<Reveal>,
}

/// One line of the comparison list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompareSummary {
    pub id: CompareId,
    /// The first 120 characters of the question.
    pub prompt: String,
    pub created_at: i64,
    pub voted: bool,
    pub reveal: Option<Reveal>,
}

fn reveal_of(s: &Session) -> Option<Reveal> {
    s.vote.map(|verdict| Reveal {
        name_a: s.name_a.clone(),
        name_b: s.name_b.clone(),
        verdict,
    })
}

fn view_of(s: Session) -> CompareView {
    CompareView {
        id: s.id,
        can_vote: s.vote.is_none()
            && s.status_a == SideStatus::Done
            && s.status_b == SideStatus::Done,
        reveal: reveal_of(&s),
        prompt: s.prompt,
        answer_a: s.answer_a,
        answer_b: s.answer_b,
        status_a: s.status_a,
        status_b: s.status_b,
    }
}

pub fn get(store: &Store, id: CompareId) -> Result<CompareView> {
    repo::get_session(store, id).map(view_of)
}

/// Newest first.
pub fn list(store: &Store) -> Result<Vec<CompareSummary>> {
    Ok(repo::list_sessions(store)?
        .into_iter()
        .map(|s| CompareSummary {
            id: s.id,
            prompt: s.prompt.chars().take(SUMMARY_PROMPT_CHARS).collect(),
            created_at: s.created_at,
            voted: s.vote.is_some(),
            reveal: reveal_of(&s),
        })
        .collect())
}

// ------------------------------------------------------------------ start

/// The name of installed model `id`, or why it cannot be used. This runs
/// before any answer exists, so naming the model tells the person nothing
/// they do not know.
fn usable_model(store: &Store, catalog: &Catalog, id: i64) -> Result<String> {
    match models::get(store, id) {
        Ok(row) => {
            let name = library::model_name(catalog, &row);
            if Path::new(&row.path).is_file() {
                Ok(name)
            } else {
                Err(AppError::Invalid(format!(
                    "The file for {name} is missing from the model folder. Download it again, or choose another model."
                )))
            }
        }
        Err(AppError::NotFound) => Err(AppError::Invalid(
            match library::deleted_model_name(store, id) {
                Some(name) => format!("{name} is no longer installed. Choose another model."),
                None => library::MSG_NOT_INSTALLED.to_string(),
            },
        )),
        Err(e) => Err(e),
    }
}

/// Checks everything that can be known up front and, only if all of it is
/// fine, saves the session. `swap` puts `two` on side A. Refuses before
/// anything is saved: an empty or over-long question, the same model twice,
/// a model that is not installed or whose file is gone, and a comparison
/// already running.
///
/// The busy check is the claim itself: the returned guard holds
/// `COMPARE_SLOT` and goes to `launch`, so of two calls at once exactly one
/// succeeds, and the other is refused before any session row, side write or
/// event. Dropping the guard frees the slot.
pub fn begin(
    store: &Store,
    streams: &Arc<ActiveStreams>,
    prompt: &str,
    one: i64,
    two: i64,
    swap: bool,
) -> Result<(CompareId, StreamGuard)> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return Err(AppError::Invalid(MSG_EMPTY_PROMPT.into()));
    }
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(AppError::Invalid(MSG_PROMPT_TOO_LONG.into()));
    }
    if one == two {
        return Err(AppError::Invalid(MSG_SAME_MODEL.into()));
    }
    let catalog = catalog::load();
    let name_one = usable_model(store, &catalog, one)?;
    let name_two = usable_model(store, &catalog, two)?;
    let guard = reserve_slot(streams, MSG_ALREADY_RUNNING)?;
    let (a, b) = if swap {
        ((two, name_two), (one, name_one))
    } else {
        ((one, name_one), (two, name_two))
    };
    let id = repo::create_session(store, prompt, (a.0, &a.1), (b.0, &b.1))?;
    Ok((id, guard))
}

/// A plain sentence for a run that could not start. Comparison wording: a
/// stop reads "Stopped. You can try again.", not the page copy.
fn start_failure_text(e: &AppError) -> String {
    match e {
        AppError::Cancelled => MSG_START_STOPPED.to_string(),
        AppError::TooBig { .. } => MSG_START_TOO_BIG.to_string(),
        other => other.to_string(),
    }
}

/// A run that could not start: every side it was to write is marked
/// `Failed` (the session stays, so the person can retry or delete it) and
/// each gets an `Error` event, which also ends any loading shown. The log
/// line carries the session id and the kind of error only (never its
/// detail, which could quote a model file).
///
/// A refusal because a comparison already holds the slot is not this run's
/// failure: it writes nothing and sends nothing (the sides belong to the
/// run that holds the slot).
fn fail_start(ctx: &RunCtx, id: CompareId, sides: &[Side], e: &AppError) {
    crate::log_warn!("comparison {} could not start ({})", id.0, e.kind());
    if is_busy(e) {
        return;
    }
    let text = start_failure_text(e);
    for &side in sides {
        if repo::set_side(&ctx.store, id, side, SideStatus::Failed, None).is_err() {
            crate::log_error!(
                "could not save comparison {} side {:?} as failed",
                id.0,
                side
            );
        }
        (ctx.sink)(CompareStream {
            session: id,
            side,
            kind: CompareStreamKind::Error,
            text: Some(text.clone()),
        });
    }
}

fn is_busy(e: &AppError) -> bool {
    matches!(e, AppError::Invalid(m) if m == MSG_ALREADY_RUNNING || m == MSG_COMPARE_RUNNING)
}

/// Starts writing `sides` of `id` (holding `guard`, from `begin` or
/// `begin_retry`) and waits for the run to end. If it cannot start (the
/// question does not fit the model, a model is gone, a stop came during
/// loading), the sides are marked failed and an event says so.
pub async fn launch(ctx: RunCtx, id: CompareId, sides: Vec<Side>, guard: StreamGuard) {
    match CompareRun::start_reserved(ctx.clone(), id, sides.clone(), guard).await {
        Ok(run) => run.finished().await,
        Err(e) => fail_start(&ctx, id, &sides, &e),
    }
}

/// The sides `retry_compare` runs: every side that is not `Done`. Refused
/// while any comparison runs, for a voted session, and when nothing is left
/// to run. Like `begin`, it claims `COMPARE_SLOT` in the same step as the
/// busy check and returns the guard for `launch`.
pub fn begin_retry(
    store: &Store,
    streams: &Arc<ActiveStreams>,
    id: CompareId,
) -> Result<(Vec<Side>, StreamGuard)> {
    let guard = reserve_slot(streams, MSG_COMPARE_RUNNING)?;
    let s = repo::get_session(store, id)?;
    if s.vote.is_some() {
        return Err(AppError::Failed(repo::MSG_PICKED.into()));
    }
    let sides: Vec<Side> = [(Side::A, s.status_a), (Side::B, s.status_b)]
        .into_iter()
        .filter(|(_, status)| *status != SideStatus::Done)
        .map(|(side, _)| side)
        .collect();
    if sides.is_empty() {
        return Err(AppError::Invalid(MSG_ALL_DONE.into()));
    }
    Ok((sides, guard))
}

/// Asks the running comparison to stop. Returns whether one was running.
pub fn stop(streams: &ActiveStreams) -> bool {
    streams.stop_slot(COMPARE_SLOT)
}

/// Records the vote and returns the reveal. Refused unless both answers are
/// finished, and once only (both enforced by the repository). It does not
/// need either model to still be installed.
pub fn vote(store: &Store, id: CompareId, verdict: Verdict) -> Result<Reveal> {
    repo::cast_vote(store, id, verdict)?;
    let s = repo::get_session(store, id)?;
    reveal_of(&s).ok_or(AppError::NotFound)
}

/// Deletes a comparison and its vote. Refused while any comparison runs.
pub fn delete(store: &Store, streams: &ActiveStreams, id: CompareId) -> Result<()> {
    if streams.is_active(COMPARE_SLOT) {
        return Err(AppError::Invalid(MSG_COMPARE_RUNNING.into()));
    }
    repo::delete_session(store, id)
}

// ---------------------------------------------------------------- commands

fn random_swap() -> Result<bool> {
    let mut b = [0u8; 1];
    getrandom::fill(&mut b).map_err(|e| AppError::Io(format!("no randomness: {e}")))?;
    Ok(b[0] & 1 == 1)
}

/// The Tauri emitter, as the run's event sink.
fn tauri_sink(app: AppHandle) -> Sink {
    Arc::new(move |ev: CompareStream| {
        let _ = app.emit(<CompareStream as tauri_specta::Event>::NAME, ev);
    })
}

fn run_in_background(
    app: AppHandle,
    state: &AppState,
    store: Arc<Store>,
    id: CompareId,
    sides: Vec<Side>,
    guard: StreamGuard,
) {
    let ctx = RunCtx {
        store,
        router: state.router.clone(),
        streams: state.active_streams.clone(),
        sink: tauri_sink(app),
    };
    tauri::async_runtime::spawn(launch(ctx, id, sides, guard));
}

/// Starts a comparison of two installed models on one question and returns
/// its id at once; the answers arrive through `compare://stream`. Which
/// model is A and which is B is chosen at random and never told before the
/// vote.
#[tauri::command]
#[specta::specta]
pub fn start_compare(
    app: AppHandle,
    state: State<'_, AppState>,
    prompt: String,
    model_one: i64,
    model_two: i64,
) -> Result<CompareId> {
    let store = state.store()?;
    let (id, guard) = begin(
        &store,
        &state.active_streams,
        &prompt,
        model_one,
        model_two,
        random_swap()?,
    )?;
    run_in_background(app, &state, store, id, vec![Side::A, Side::B], guard);
    Ok(id)
}

/// Stops the comparison being written. The answers so far are kept.
#[tauri::command]
#[specta::specta]
pub fn stop_compare(state: State<'_, AppState>, id: CompareId) {
    // One comparison runs at a time, so the id needs no lookup.
    let _ = id;
    stop(&state.active_streams);
}

/// Writes every answer that is not finished again.
#[tauri::command]
#[specta::specta]
pub fn retry_compare(app: AppHandle, state: State<'_, AppState>, id: CompareId) -> Result<()> {
    let store = state.store()?;
    let (sides, guard) = begin_retry(&store, &state.active_streams, id)?;
    run_in_background(app, &state, store, id, sides, guard);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn get_compare(state: State<'_, AppState>, id: CompareId) -> Result<CompareView> {
    let store = state.store()?;
    get(&store, id)
}

#[tauri::command]
#[specta::specta]
pub fn list_compares(state: State<'_, AppState>) -> Result<Vec<CompareSummary>> {
    let store = state.store()?;
    list(&store)
}

/// Picks the better answer (or a tie, or both bad) and reveals the models.
#[tauri::command]
#[specta::specta]
pub fn vote_compare(state: State<'_, AppState>, id: CompareId, verdict: Verdict) -> Result<Reveal> {
    let store = state.store()?;
    vote(&store, id, verdict)
}

#[tauri::command]
#[specta::specta]
pub fn delete_compare(state: State<'_, AppState>, id: CompareId) -> Result<()> {
    let store = state.store()?;
    delete(&store, &state.active_streams, id)
}

/// Opens an ordinary page with the prompt and the chosen side's answer, using
/// that side's model. Only after the vote.
#[tauri::command]
#[specta::specta]
pub fn keep_chatting(
    state: State<'_, AppState>,
    id: CompareId,
    side: Side,
) -> Result<ConversationId> {
    let store = state.store()?;
    keep::keep_chatting(&store, id, side)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::run::tests::{NAME_A, NAME_B, Rig, install, long_reply, rig};
    use crate::compare::run::{MSG_SIDE_DONE, MSG_SIDE_FAILED, MSG_STOPPED};
    use crate::engine::{FakeEngine, MSG_INTERRUPTED, StreamEvent};
    use std::time::Duration;

    /// Two more models, so their ids (3 and 4) differ from the first
    /// session's id (1) and no number in a result can be mistaken for one.
    const NAME_C: &str = "Okapi-9B";
    const NAME_D: &str = "Lynx-3B";

    /// Claims the slot, then runs `sides` of `id` to the end (what the
    /// commands do after `begin` / `begin_retry`).
    async fn run_owned(ctx: RunCtx, id: CompareId, sides: Vec<Side>) {
        let guard = reserve_slot(&ctx.streams, "busy").unwrap();
        launch(ctx, id, sides, guard).await;
    }

    async fn run(r: &Rig, id: CompareId, sides: Vec<Side>) {
        run_owned(r.ctx.clone(), id, sides).await;
    }

    fn add_models(r: &Rig) -> (i64, i64) {
        let dir = Path::new(&models::get(&r.ctx.store, r.a).unwrap().path)
            .parent()
            .unwrap()
            .to_path_buf();
        (
            install(&r.ctx.store, &dir, NAME_C),
            install(&r.ctx.store, &dir, NAME_D),
        )
    }

    fn numbers(v: &serde_json::Value, out: &mut Vec<i64>) {
        match v {
            serde_json::Value::Number(n) => out.extend(n.as_i64()),
            serde_json::Value::Array(a) => a.iter().for_each(|x| numbers(x, out)),
            serde_json::Value::Object(o) => o.values().for_each(|x| numbers(x, out)),
            _ => {}
        }
    }

    /// `value` as it would reach the window: no model name, file name, repo,
    /// or model id.
    fn assert_blind<T: Serialize>(value: &T, models: &[i64], what: &str) {
        let json = serde_json::to_string(value).unwrap();
        let lower = json.to_lowercase();
        for name in [NAME_A, NAME_B, NAME_C, NAME_D] {
            assert!(!lower.contains(&name.to_lowercase()), "{what}: {json}");
        }
        for word in ["gguf", "org/", "name"] {
            assert!(!lower.contains(word), "{what} has {word}: {json}");
        }
        let mut ints = Vec::new();
        numbers(&serde_json::from_str(&json).unwrap(), &mut ints);
        for m in models {
            assert!(!ints.contains(m), "{what} carries model id {m}: {json}");
        }
    }

    #[tokio::test]
    async fn names_hidden_until_voted() {
        let r = rig();
        let (c, d) = add_models(&r);
        r.launcher.engine(c).push_reply("alpha answer");
        r.launcher.engine(d).push_reply("beta answer");
        let streams = &r.ctx.streams;
        let id = begin(&r.ctx.store, streams, "Why is the sky blue?", c, d, false)
            .unwrap()
            .0;
        let ids = [c, d];
        // Before anything ran.
        assert_blind(&get(&r.ctx.store, id).unwrap(), &ids, "fresh view");
        assert_blind(&list(&r.ctx.store).unwrap(), &ids, "fresh list");

        run(&r, id, vec![Side::A, Side::B]).await;
        for e in r.events() {
            assert_blind(&e, &ids, "event");
        }
        let view = get(&r.ctx.store, id).unwrap();
        assert_blind(&view, &ids, "finished view");
        assert_blind(&list(&r.ctx.store).unwrap(), &ids, "finished list");
        assert_eq!(
            (view.answer_a.as_str(), view.answer_b.as_str()),
            ("alpha answer", "beta answer")
        );
        assert!(view.can_vote);
        assert_eq!(view.reveal, None);
        assert!(!list(&r.ctx.store).unwrap()[0].voted);

        let reveal = vote(&r.ctx.store, id, Verdict::B).unwrap();
        assert_eq!(
            reveal,
            Reveal {
                name_a: NAME_C.into(),
                name_b: NAME_D.into(),
                verdict: Verdict::B
            }
        );
        let view = get(&r.ctx.store, id).unwrap();
        assert!(!view.can_vote);
        assert_eq!(view.reveal, Some(reveal.clone()));
        let entry = &list(&r.ctx.store).unwrap()[0];
        assert!(entry.voted);
        assert_eq!(entry.reveal, Some(reveal));
    }

    #[tokio::test]
    async fn a_failed_run_and_its_error_events_stay_blind() {
        let r = rig();
        let (c, d) = add_models(&r);
        // An engine error that quotes a model file, on the second side.
        r.launcher.engine(c).push_reply("fine");
        r.launcher.engine(d).push_script(vec![
            StreamEvent::Token("x".into()),
            StreamEvent::Error(format!("could not read models/{NAME_D}.gguf")),
        ]);
        let id = begin(&r.ctx.store, &r.ctx.streams, "p", c, d, false)
            .unwrap()
            .0;
        run(&r, id, vec![Side::A, Side::B]).await;
        for e in r.events() {
            assert_blind(&e, &[c, d], "event");
        }
        let last = r.events().last().cloned().unwrap();
        assert_eq!(last.text.as_deref(), Some(MSG_SIDE_FAILED));
        assert_blind(&get(&r.ctx.store, id).unwrap(), &[c, d], "view");
    }

    #[tokio::test]
    async fn start_refuses_same_model_and_missing_file() {
        let r = rig();
        let (store, streams) = (&r.ctx.store, &r.ctx.streams);
        let go = |p: &str, one: i64, two: i64| {
            begin(store, streams, p, one, two, false).map(|(id, _guard)| id)
        };
        let msg = |res: Result<CompareId>| res.unwrap_err().to_string();
        let none = || assert!(repo::list_sessions(store).unwrap().is_empty());

        assert_eq!(
            msg(go("hi", r.a, r.a)),
            "Choose two different models to compare."
        );
        assert_eq!(msg(go("", r.a, r.b)), MSG_EMPTY_PROMPT);
        assert_eq!(msg(go("  \n\t ", r.a, r.b)), MSG_EMPTY_PROMPT);
        assert_eq!(msg(go(&"x".repeat(20_001), r.a, r.b)), MSG_PROMPT_TOO_LONG);
        // Characters, not bytes: 20,000 two-byte characters are fine.
        assert!(go(&"é".repeat(MAX_PROMPT_CHARS), r.a, r.b).is_ok());
        repo::delete_session(store, repo::list_sessions(store).unwrap()[0].id).unwrap();
        none();

        // A model that is not installed (an id that never existed)...
        assert_eq!(msg(go("hi", r.a, 999)), library::MSG_NOT_INSTALLED);
        assert_eq!(msg(go("hi", 999, r.b)), library::MSG_NOT_INSTALLED);
        // ... one that was deleted (its name is known, so it is named) ...
        let (c, _) = add_models(&r);
        let gone = models::get(store, c).unwrap();
        std::fs::remove_file(&gone.path).unwrap();
        // ... and one whose file is missing.
        let text = msg(go("hi", r.a, c));
        assert!(text.contains(NAME_C), "{text}");
        assert!(text.contains("missing"), "{text}");
        let text = msg(go("hi", c, r.a));
        assert!(text.contains(NAME_C), "{text}");
        models::remove_installed(store, c).unwrap();
        let mut names = std::collections::BTreeMap::new();
        names.insert(c.to_string(), NAME_C.to_string());
        crate::store::settings::set(store, library::DELETED_MODEL_NAMES, &names).unwrap();
        let text = msg(go("hi", r.a, c));
        assert!(
            text.contains(NAME_C) && text.contains("no longer installed"),
            "{text}"
        );
        none();
        // Nothing started: the engine was never asked for anything.
        assert!(r.events().is_empty());
        assert!(streams.is_idle());
    }

    #[tokio::test]
    async fn the_sides_are_assigned_at_random_by_the_caller() {
        let r = rig();
        let (store, streams) = (&r.ctx.store, &r.ctx.streams);
        let plain = begin(store, streams, "p", r.a, r.b, false).unwrap().0;
        let swapped = begin(store, streams, "p", r.a, r.b, true).unwrap().0;
        let s = repo::get_session(store, plain).unwrap();
        assert_eq!((s.model_a, s.name_a.as_str()), (r.a, NAME_A));
        assert_eq!((s.model_b, s.name_b.as_str()), (r.b, NAME_B));
        let s = repo::get_session(store, swapped).unwrap();
        assert_eq!((s.model_a, s.name_a.as_str()), (r.b, NAME_B));
        assert_eq!((s.model_b, s.name_b.as_str()), (r.a, NAME_A));
        // The prompt is stored without the whitespace around it.
        assert_eq!(
            repo::get_session(
                store,
                begin(store, streams, "  q \n", r.a, r.b, false).unwrap().0
            )
            .unwrap()
            .prompt,
            "q"
        );
        // The coin really lands on both sides.
        let mut seen = [false; 2];
        for _ in 0..200 {
            seen[usize::from(random_swap().unwrap())] = true;
        }
        assert_eq!(seen, [true, true]);
    }

    #[tokio::test]
    async fn a_start_that_fails_marks_the_sides_failed_and_keeps_the_session() {
        let r = rig();
        // Side A's model has room for only a few words.
        r.launcher.set_engine(r.a, FakeEngine::new(64));
        let id = begin(
            &r.ctx.store,
            &r.ctx.streams,
            &long_reply(100),
            r.a,
            r.b,
            false,
        )
        .unwrap()
        .0;
        run(&r, id, vec![Side::A, Side::B]).await;

        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Failed, SideStatus::Failed)
        );
        assert_eq!(repo::list_sessions(&r.ctx.store).unwrap().len(), 1);
        let errors: Vec<_> = r
            .events()
            .into_iter()
            .filter(|e| e.kind == CompareStreamKind::Error)
            .collect();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].side, Side::A);
        assert_eq!(errors[1].side, Side::B);
        for e in &errors {
            assert_eq!(e.text.as_deref(), Some(MSG_START_TOO_BIG));
            assert_blind(e, &[], "event");
        }
        assert!(r.ctx.streams.is_idle());
        // The person can delete it ...
        delete(&r.ctx.store, &r.ctx.streams, id).unwrap();
        assert!(repo::list_sessions(&r.ctx.store).unwrap().is_empty());
    }

    #[test]
    fn a_stopped_start_reads_as_a_comparison_not_a_page() {
        assert_eq!(
            start_failure_text(&AppError::Cancelled),
            "Stopped. You can try again."
        );
        assert_eq!(
            start_failure_text(&AppError::TooBig {
                needed: 9,
                available: 3
            }),
            MSG_START_TOO_BIG
        );
        assert_eq!(
            start_failure_text(&AppError::Invalid("A plain sentence.".into())),
            "A plain sentence."
        );
        for text in [MSG_START_STOPPED, MSG_START_TOO_BIG, MSG_ALL_DONE] {
            assert!(!text.contains('\u{2014}'), "{text}");
        }
    }

    #[tokio::test]
    async fn start_is_refused_before_a_session_while_one_runs() {
        let r = rig();
        let a = r.launcher.engine(r.a);
        a.push_reply(&long_reply(200));
        a.set_delay(Some(Duration::from_millis(10)));
        let id = begin(&r.ctx.store, &r.ctx.streams, "one", r.a, r.b, false)
            .unwrap()
            .0;
        let task = tokio::spawn(run_owned(r.ctx.clone(), id, vec![Side::A, Side::B]));
        r.wait_for_token().await;

        let err = begin(&r.ctx.store, &r.ctx.streams, "two", r.a, r.b, false)
            .err()
            .unwrap();
        assert_eq!(err.to_string(), MSG_ALREADY_RUNNING);
        assert_eq!(repo::list_sessions(&r.ctx.store).unwrap().len(), 1);

        // Retry and delete are refused for any comparison while it runs.
        let other = r.session("other");
        for target in [id, other] {
            assert_eq!(
                begin_retry(&r.ctx.store, &r.ctx.streams, target)
                    .err()
                    .unwrap()
                    .to_string(),
                MSG_COMPARE_RUNNING
            );
            assert_eq!(
                delete(&r.ctx.store, &r.ctx.streams, target)
                    .unwrap_err()
                    .to_string(),
                MSG_COMPARE_RUNNING
            );
        }
        assert_eq!(repo::list_sessions(&r.ctx.store).unwrap().len(), 2);

        // Stop goes through the slot, no handle needed.
        assert!(stop(&r.ctx.streams));
        task.await.unwrap();
        assert!(!stop(&r.ctx.streams));
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Failed, SideStatus::Pending)
        );
        let last = r.events().last().cloned().unwrap();
        assert_eq!(last.text.as_deref(), Some(MSG_STOPPED));
        delete(&r.ctx.store, &r.ctx.streams, id).unwrap();
        delete(&r.ctx.store, &r.ctx.streams, other).unwrap();
    }

    #[tokio::test]
    async fn retry_runs_only_the_sides_that_are_not_done() {
        let r = rig();
        let store = &r.ctx.store;
        r.launcher.engine(r.a).push_reply("whole a");
        r.launcher.engine(r.b).push_script(vec![
            StreamEvent::Token("half".into()),
            StreamEvent::Error(MSG_INTERRUPTED.into()),
        ]);
        let id = begin(store, &r.ctx.streams, "p", r.a, r.b, false)
            .unwrap()
            .0;
        // Nothing has run: both sides would run.
        assert_eq!(
            begin_retry(store, &r.ctx.streams, id).unwrap().0,
            vec![Side::A, Side::B]
        );
        run(&r, id, vec![Side::A, Side::B]).await;
        assert!(vote(store, id, Verdict::A).is_err());

        let sides = begin_retry(store, &r.ctx.streams, id).unwrap().0;
        assert_eq!(sides, vec![Side::B]);
        r.launcher.engine(r.b).push_reply("whole b");
        run(&r, id, sides).await;
        let s = r.get(id);
        assert_eq!(
            (s.answer_a.as_str(), s.answer_b.as_str()),
            ("whole a", "whole b")
        );
        assert_eq!(r.launcher.engine(r.a).requests().len(), 1);

        // Everything done: nothing to retry. A Done side is never run again.
        assert_eq!(
            begin_retry(store, &r.ctx.streams, id)
                .err()
                .unwrap()
                .to_string(),
            MSG_ALL_DONE
        );
        let err = CompareRun::start(r.ctx.clone(), id, vec![Side::A])
            .await
            .err()
            .unwrap();
        assert_eq!(err.to_string(), MSG_SIDE_DONE);
        // After the vote, retry is refused.
        vote(store, id, Verdict::Tie).unwrap();
        assert_eq!(
            begin_retry(store, &r.ctx.streams, id)
                .err()
                .unwrap()
                .to_string(),
            repo::MSG_PICKED
        );
        assert!(matches!(
            begin_retry(store, &r.ctx.streams, CompareId(99)),
            Err(AppError::NotFound)
        ));
    }

    #[tokio::test]
    async fn back_to_back_retries_give_exactly_one_ok() {
        let r = rig();
        let store = &r.ctx.store;
        let id = r.session("p");
        let before = r.get(id);

        let first = begin_retry(store, &r.ctx.streams, id);
        let second = begin_retry(store, &r.ctx.streams, id);
        assert_eq!([first.is_ok(), second.is_ok()], [true, false]);
        assert_eq!(
            second.err().unwrap().to_string(),
            MSG_COMPARE_RUNNING,
            "the loser is told plainly"
        );
        // The loser wrote nothing and sent nothing, while the winner holds on.
        assert_eq!(r.get(id), before);
        assert!(r.events().is_empty());

        // The winner runs both sides to the end, untouched by the loser.
        let (sides, guard) = first.unwrap();
        assert_eq!(sides, vec![Side::A, Side::B]);
        launch(r.ctx.clone(), id, sides, guard).await;
        let s = r.get(id);
        assert_eq!(
            (s.status_a, s.status_b),
            (SideStatus::Done, SideStatus::Done)
        );
        assert!(
            r.events()
                .iter()
                .all(|e| e.kind != CompareStreamKind::Error)
        );
        assert!(r.ctx.streams.is_idle());
        // Once it has ended, the slot is free again.
        assert!(begin_retry(store, &r.ctx.streams, id).is_err());
        assert!(r.ctx.streams.is_idle());
    }

    #[tokio::test]
    async fn back_to_back_starts_make_exactly_one_session() {
        let r = rig();
        let store = &r.ctx.store;
        let first = begin(store, &r.ctx.streams, "one", r.a, r.b, false);
        let second = begin(store, &r.ctx.streams, "two", r.a, r.b, true);
        assert_eq!([first.is_ok(), second.is_ok()], [true, false]);
        assert_eq!(second.err().unwrap().to_string(), MSG_ALREADY_RUNNING);
        // One row, no junk entry, no event.
        let rows = repo::list_sessions(store).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].prompt, "one");
        assert!(r.events().is_empty());

        // A refusal for bad input holds nothing either.
        drop(first);
        assert!(begin(store, &r.ctx.streams, "", r.a, r.b, false).is_err());
        assert!(begin(store, &r.ctx.streams, "x", r.a, r.a, false).is_err());
        assert!(r.ctx.streams.is_idle());
        assert_eq!(repo::list_sessions(store).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_busy_refusal_never_writes_for_a_run_it_does_not_own() {
        let r = rig();
        r.launcher.engine(r.a).push_reply("whole a");
        r.launcher.engine(r.b).push_reply("whole b");
        let id = r.session("p");
        run(&r, id, vec![Side::A, Side::B]).await;
        let before = r.get(id);
        let events = r.events().len();
        // Even if a busy refusal reaches `fail_start`, a finished side stays
        // finished and nothing is sent.
        for msg in [MSG_ALREADY_RUNNING, MSG_COMPARE_RUNNING] {
            fail_start(
                &r.ctx,
                id,
                &[Side::A, Side::B],
                &AppError::Invalid(msg.into()),
            );
        }
        assert_eq!(&r.get(id), &before);
        assert_eq!(r.events().len(), events);
    }

    #[tokio::test]
    async fn vote_needs_both_answers() {
        let r = rig();
        let store = &r.ctx.store;
        r.launcher.engine(r.a).push_reply("a text");
        r.launcher.engine(r.b).push_script(vec![
            StreamEvent::Token("part".into()),
            StreamEvent::Error(MSG_INTERRUPTED.into()),
        ]);
        let id = begin(store, &r.ctx.streams, "p", r.a, r.b, false)
            .unwrap()
            .0;
        // Not yet run, then one side Failed: both refused.
        assert!(vote(store, id, Verdict::A).is_err());
        run(&r, id, vec![Side::A, Side::B]).await;
        assert_eq!(r.get(id).status_b, SideStatus::Failed);
        assert!(!get(store, id).unwrap().can_vote);
        assert!(vote(store, id, Verdict::A).is_err());
        assert_eq!(get(store, id).unwrap().reveal, None);

        // Finish it, vote once, and the second vote is refused.
        r.launcher.engine(r.b).push_reply("b text");
        run(&r, id, vec![Side::B]).await;
        assert!(get(store, id).unwrap().can_vote);
        let reveal = vote(store, id, Verdict::A).unwrap();
        assert_eq!(reveal.verdict, Verdict::A);
        assert!(vote(store, id, Verdict::B).is_err());
        assert_eq!(get(store, id).unwrap().reveal.unwrap().verdict, Verdict::A);

        // The vote does not need the models: delete both and vote on another.
        let second = r.session("q");
        repo::set_side(store, second, Side::A, SideStatus::Done, Some("x")).unwrap();
        repo::set_side(store, second, Side::B, SideStatus::Done, Some("y")).unwrap();
        for m in [r.a, r.b] {
            std::fs::remove_file(&models::get(store, m).unwrap().path).unwrap();
            models::remove_installed(store, m).unwrap();
        }
        let reveal = vote(store, second, Verdict::BothBad).unwrap();
        assert_eq!(
            (reveal.name_a.as_str(), reveal.name_b.as_str()),
            (NAME_A, NAME_B)
        );
    }

    #[test]
    fn list_shows_the_first_120_characters_newest_first() {
        let (_d, _k, store) = crate::store::testutil::fresh();
        let long = "é".repeat(130);
        let first = repo::create_session(&store, &long, (1, "A"), (2, "B")).unwrap();
        let second = repo::create_session(&store, "short", (1, "A"), (2, "B")).unwrap();
        let all = list(&store).unwrap();
        assert_eq!(
            all.iter().map(|s| s.id).collect::<Vec<_>>(),
            vec![second, first]
        );
        assert_eq!(all[0].prompt, "short");
        assert_eq!(all[1].prompt.chars().count(), 120);
        assert!(
            all.iter()
                .all(|s| !s.voted && s.reveal.is_none() && s.created_at > 0)
        );
        assert!(matches!(
            get(&store, CompareId(99)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn wire_shapes_are_camel_case() {
        let v = CompareView {
            id: CompareId(3),
            prompt: "p".into(),
            answer_a: "a".into(),
            answer_b: "b".into(),
            status_a: SideStatus::Done,
            status_b: SideStatus::Running,
            can_vote: false,
            reveal: Some(Reveal {
                name_a: "X".into(),
                name_b: "Y".into(),
                verdict: Verdict::BothBad,
            }),
        };
        let j = serde_json::to_value(&v).unwrap();
        assert_eq!(
            j,
            serde_json::json!({
                "id": 3, "prompt": "p", "answerA": "a", "answerB": "b",
                "statusA": "done", "statusB": "running", "canVote": false,
                "reveal": {"nameA": "X", "nameB": "Y", "verdict": "both_bad"}
            })
        );
    }
}
