# Plan 3: Blind Compare and Personal Leaderboard Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person can send one prompt to two of their installed models, read the answers as A and B without knowing which model wrote which, vote, and see the names. Votes build a personal leaderboard (overall and per category) that can suggest a better default model. "Keep chatting with this one" turns a result into a normal page.

**Architecture:** A new `compare` module (rating math, run service) over two new tables. The run service takes the engine through a new `EngineRouter::engine_for_model` that reuses Plan 2's switch lock and stream-slot rules; a comparison holds one reserved slot, so it can never unload a model a page is writing with, and a page can never unload the model a comparison is writing with. Answers stream to the window as `CompareStream` events. Ratings are not stored: they are replayed from the votes on demand. The UI adds two views (Compare, Leaderboard) beside Settings.

**Tech Stack:** Unchanged from Plan 2. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-11-27-local-chat-app-design.md` §6.5 (and §8.2, §8.4, §9 for accessibility, §8.5 for testing). The "Decisions" below are my calls on what the spec leaves to the builder; the owner may override any of them.

**Earlier plans:** Plan 1 (core), Plan 2 (library, presets, remote engine, passphrase, the name Nart), both merged to `main`. **Later:** Plan 4 (signing, updater, logo, landing page, README story, beta, the optional faster NVIDIA engine moved from Plan 2).

## Decisions (builder's calls under spec §6.5)

1. **Local models only.** Compare offers installed models on this computer, as the spec says. The remote engine is excluded, so a comparison never sends a prompt off the computer and needs no remote labelling.
2. **One model at a time, always.** Plan 2's router loads one local model at once. Answer A is written first, then the second model loads ("Loading the second model...") and writes B. Which model is A is chosen at random per comparison and stored, so a reload shows the same assignment and run order does not tell which is which.
3. **Elo, replayed, not stored.** Start 1000, K = 24, votes replayed in the order they were cast. A tie scores 0.5 each. "Both bad" is kept and counted but moves no rating. The spec's `ratings` table sketch is superseded: derived data in its own table can drift from the votes, and the data is tiny.
4. **Categories** are `writing`, `coding`, `questions` or none, chosen when the comparison starts. A category board replays only that category's votes.
5. **Same settings for both models:** the default preset's system prompt and sampling, so only the model differs.
6. **Default-model suggestion** (overall board only): the highest-rated installed model other than the current default, with at least 6 decided comparisons, whose rating is at least 40 above the default's (an unrated default counts as 1000). "Not now" remembers that model and stays quiet until a different model qualifies.
7. **History** lives on the Leaderboard page ("Your comparisons"), not in the page list. Deleting a comparison deletes its vote and the ratings change.
8. **Keep chatting** works after the vote, for either answer; the winner's button comes first.
9. **A failed side blocks the vote.** If either model fails or is stopped, the comparison shows the plain reason and offers "Try again" for the unfinished side. No vote can be cast until both answers are complete.

## Global Constraints

- **Internal identity never changes.** Bundle identifier `dev.localchat.app`, data folder `localchat`, credential entry `dev.localchat.app` / `db-key`, Rust package `localchat`. Display name "Nart" lives only in `src-tauri/src/brand.rs` and `src/brand.ts`.
- **No outbound call except through `net::NetDoor`.** Compare adds none. `scripts/check-no-direct-http.ps1` keeps passing. The CSP stays byte-exact.
- **In-app copy:** plain language, no em dashes, notebook voice. Errors name the problem and the recovery.
- **Blind means blind:** before the vote, no command result, event, error text, log line or accessible name carries either model's name or id.
- **Every UI task reads `~/.claude/skills/impeccable/reference/craft-floor.md` first.** Guidance only; never run the `impeccable` CLI. Tokens from `src/design/tokens.css` only, both themes checked, no AI-made tells, motion 150-250 ms and honoring reduced motion.
- **Accessibility (spec §9):** the whole compare flow, including the vote, works by keyboard; visible focus; streaming text in polite, throttled live regions; AA contrast.
- **Schema changes are numbered migrations** with tests. A Plan 2 database must open and migrate without data loss.
- **Rust:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`. **TS:** `tsc`, ESLint, Prettier clean. Regenerate `src/ipc/bindings.ts` (`UPDATE_BINDINGS=1 cargo test bindings_are_current`) after any command or event change.
- **Windows build:** Strawberry Perl first on PATH. Don't launch the real engine or the app (Norton kills the unsigned sidecar on the dev PC). Use `MOSS_MOCK_IPC=1` for screenshots. Live checks that need the engine are owner steps.
- **Models:** cheap models for mechanical tasks; the most capable only for tasks marked **(risky)**.
- **Commits** end with the attribution line the session's instructions give. Never commit `docs/HANDOFF.md`.

## Review Focus

1. **A model fails, is stopped, or the app closes mid-comparison.** The partial answer is kept, the side is marked failed with a plain reason, "Try again" re-runs only unfinished sides, and no vote is possible. Pinned in Task 4 (`failed_side_keeps_partial_and_blocks_vote`, `restart_marks_running_sides_failed`).
2. **Names leaking before the vote** (in `get_compare`, `list_compares`, events or errors). Pinned in Task 5 (`names_hidden_until_voted`).
3. **Same model twice, fewer than two installed models, or a model deleted after the answers were written.** Same model and missing files are refused with plain reasons; a vote on a comparison whose model was since deleted still works and the leaderboard shows the name as removed. Pinned in Task 5 (`start_refuses_same_model_and_missing_file`) and Task 2 (`removed_model_stays_on_the_board`).
4. **Voting twice, voting before both answers finish, or a double click.** Exactly one vote is stored; the rest are refused. Pinned in Task 1 (`second_vote_is_refused`) and Task 5 (`vote_needs_both_answers`).
5. **Degenerate leaderboards:** no votes, all ties, only "both bad", one model winning everything, a single model. Ratings stay finite, the page shows a plain empty state, and no suggestion is made on thin data or for a removed model. Pinned in Task 2 (`degenerate_boards_are_finite_and_quiet`).

A sixth interaction is pinned in Task 3: a page writing a reply and a comparison share one local engine, and neither may unload the model the other is writing with.

---

## File Structure (new and changed)

```
src-tauri/src/
  store/migrations/004_compare.sql              # NEW: compare_sessions, compare_votes
  store/compare.rs                              # NEW: repository (sessions, votes, queries)
  store/mod.rs                                  # + migration 004; running sides -> failed at open
  compare/
    mod.rs                                      # NEW: types shared by service and commands
    rating.rs                                   # NEW: Elo replay, board rows, suggestion (pure)
    run.rs                                      # NEW: run service (sequential A then B, events)
    keep.rs                                     # NEW: keep chatting
  chat/service.rs                               # + COMPARE_SLOT, audit of slot readers
  engine/router.rs                              # + engine_for_model
  chat/export.rs                                # + comparisons file in export_all
  commands/compare.rs                           # NEW (thin)
  lib.rs                                        # register commands + CompareStream event
src/features/compare/                           # NEW
  Compare.tsx, CompareStart.tsx, AnswerPane.tsx, VoteBar.tsx, useCompare.ts, compare.css
src/features/leaderboard/                       # NEW
  Leaderboard.tsx, BoardTable.tsx, History.tsx, Suggestion.tsx, leaderboard.css
src/app/Sidebar.tsx, src/App.tsx                # + Compare / Leaderboard entries and views
src/dev/mockTauri.ts                            # + compare scenes
e2e/compare.e2e.ts                              # NEW (written here, run in CI)
```

---

### Task 1: Migration 004 and the compare repository

**Files:**
- Create: `src-tauri/src/store/migrations/004_compare.sql`, `src-tauri/src/store/compare.rs`
- Modify: `src-tauri/src/store/mod.rs` (register migration and module; in `open_keyed`, next to the streaming-messages reset, set sides left `running` or `pending` by a closed app to `failed`)

**Interfaces:**
- Produces (in `store::compare`, all `Serialize`/`specta::Type` where they cross IPC):
  - `CompareId(pub i64)`, `#[serde(transparent)]`.
  - `Category { Writing, Coding, Questions }`, serde lowercase.
  - `Side { A, B }`, serde `"a"`/`"b"`. `Verdict { A, B, Tie, BothBad }`, serde `"a"`/`"b"`/`"tie"`/`"both_bad"`.
  - `SideStatus { Pending, Running, Done, Failed }`, serde lowercase.
  - `Session { id, prompt, category: Option<Category>, model_a: i64, name_a: String, model_b: i64, name_b: String, answer_a: String, answer_b: String, status_a: SideStatus, status_b: SideStatus, created_at: i64, vote: Option<Verdict>, voted_at: Option<i64> }`
  - `create_session(store, prompt: &str, category: Option<Category>, model_a: (i64, &str), model_b: (i64, &str)) -> Result<CompareId>` (the caller has already decided which model is A)
  - `get_session(store, CompareId) -> Result<Session>` (`AppError::NotFound` when absent)
  - `list_sessions(store) -> Result<Vec<Session>>` (newest first)
  - `set_side(store, CompareId, Side, status: SideStatus, answer: Option<&str>) -> Result<()>` (answer `None` leaves the text as it is)
  - `cast_vote(store, CompareId, Verdict) -> Result<()>` (refuses unless both sides are `Done`; refuses a second vote)
  - `delete_session(store, CompareId) -> Result<()>`
  - `votes_in_order(store, Option<Category>) -> Result<Vec<(i64, i64, Verdict)>>` (model_a, model_b, verdict, ordered by `voted_at`, then session id)
- Tables: `compare_sessions(id INTEGER PRIMARY KEY AUTOINCREMENT, prompt, category CHECK in the three tags or NULL, model_a, name_a, model_b, name_b, answer_a DEFAULT '', answer_b DEFAULT '', status_a, status_b CHECK in the four statuses DEFAULT 'pending', created_at)` and `compare_votes(session_id INTEGER PRIMARY KEY REFERENCES compare_sessions(id) ON DELETE CASCADE, verdict CHECK in the four values, voted_at)`. Model ids carry **no foreign key**: deleting a model must not delete or block its comparisons; the name is stored as a snapshot.

- [ ] **Step 1: Write the failing tests** in `store/compare.rs`:
  - `second_vote_is_refused`: after one `cast_vote`, a second (same or different verdict) returns `Err`, and `votes_in_order` has one row.
  - `vote_refused_until_both_sides_done`: with side B `Running` or `Failed`, `cast_vote` is `Err` and nothing is stored.
  - `delete_removes_the_vote`: after `delete_session`, `votes_in_order` is empty.
  - `restart_marks_running_sides_failed`: a session with `Running`/`Pending` sides, after the store is dropped and reopened (`testutil::open` on the same dir and key), reads `Failed` for those sides and keeps their partial `answer_*`; a `Done` side stays `Done`.
  - `deleting_a_model_keeps_its_comparisons`: after removing the models row, `get_session` still returns the stored names.
  - `plan2_database_migrates_to_004`: a database at migration 003 (build it by running only the first three migrations, as `plan1_database_migrates_without_loss` does) opens, gains both tables, and keeps its conversations.
- [ ] **Step 2: Run** `cargo test --lib compare` in `src-tauri`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement** the migration, the module and the open-time reset. `cast_vote` checks both statuses and inserts in one transaction; the primary key on `session_id` is the backstop for a double click.
- [ ] **Step 4: Run** `cargo test --lib compare store::`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(compare): migration 004 and the comparison repository`.

---

### Task 2: Ratings, board and suggestion

**Files:**
- Create: `src-tauri/src/compare/mod.rs` (declares `rating`, `run`, `keep`; start with `rating` only), `src-tauri/src/compare/rating.rs`
- Modify: `src-tauri/src/lib.rs` (`pub mod compare;`)

**Interfaces:**
- Consumes: `store::compare::{votes_in_order, Verdict, Category}`, `store::models::{list_installed, InstalledModel}`, `store::compare::list_sessions` (for names of removed models), `library::default_installed_id` (current default).
- Produces (`compare::rating`, IPC types `specta::Type`, camelCase):
  - `const START: f64 = 1000.0; const K: f64 = 24.0; const MIN_GAMES: u32 = 6; const SUGGEST_GAP: f64 = 40.0;`
  - `replay(votes: &[(i64, i64, Verdict)]) -> Vec<Row>` where `Row { model_id: i64, name: String, installed: bool, rating: i32, wins: u32, losses: u32, ties: u32, both_bad: u32, games: u32 }` (`games` counts decided comparisons: wins + losses + ties; `name` filled by the caller, so `replay` returns an internal struct without names and `board` adds them)
  - `board(store, Option<Category>) -> Result<Board>` where `Board { rows: Vec<Row>, votes: u32, suggestion: Option<Suggestion> }` and `Suggestion { model_id: i64, name: String }`; rows sorted by rating desc, then games desc, then name; `suggestion` is computed only when the category is `None`.
  - `suggest(rows: &[Row], default_model: Option<i64>, dismissed: Option<i64>) -> Option<Suggestion>` (pure; rules in Decision 6).
  - Dismissal is stored with `store::settings` under the key `compare.dismissed_suggestion` (`i64`); `dismiss_suggestion(store, model_id) -> Result<()>` writes it.

- [ ] **Step 1: Write the failing tests** in `rating.rs`:
  - `a_win_from_equal_moves_12_points`: one vote A beats B gives 1012 and 988.
  - `a_tie_between_equals_changes_nothing`; `both_bad_moves_no_rating_but_is_counted`.
  - `replay_is_deterministic_and_order_matters_only_by_vote_time`: the same vote list always gives the same rows.
  - `removed_model_stays_on_the_board`: after the model row is deleted, `board` still lists it from the session's name snapshot with `installed: false`, and `suggest` never returns it.
  - `degenerate_boards_are_finite_and_quiet`: for no votes, all ties, only both-bad, one model winning 30 times, and one model only, every `rating` is finite, no suggestion appears with fewer than `MIN_GAMES` games, and an empty board has `votes == 0`.
  - `suggestion_needs_games_gap_and_a_different_model`, `a_dismissed_model_stays_quiet_until_another_qualifies`.
  - `category_board_counts_only_that_category`.
- [ ] **Step 2: Run** `cargo test --lib rating`. Expected: FAIL.
- [ ] **Step 3: Implement.** Expected score `1 / (1 + 10^((rb - ra) / 400))`; verdict A scores `1.0`, B `0.0`, Tie `0.5` for A. Ratings are rounded only for display (`rating: i32`).
- [ ] **Step 4: Run** `cargo test --lib rating`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(compare): Elo board and the default-model suggestion`.

---

### Task 3: One engine, two kinds of user (risky: engine lifetime)

**Files:**
- Modify: `src-tauri/src/chat/service.rs` (add `pub const COMPARE_SLOT: ConversationId = ConversationId(-1);` and audit), `src-tauri/src/engine/router.rs` (`engine_for_model`), `src-tauri/src/engine/router_tests.rs`, and any reader of `ActiveStreams` the audit finds (start from `active_conversations`, `mark_engine`, the delete-all drain, `library::delete_model`).

**Interfaces:**
- Consumes: `ActiveStreams::reserve(self: &Arc<Self>, ConversationId) -> Result<StreamGuard>` (the guard exposes `cancel: CancellationToken`).
- Produces:
  - `COMPARE_SLOT`: a comparison reserves this id. Real page ids are positive, so it cannot collide; a second concurrent comparison gets `AppError::Busy`.
  - `EngineRouter::engine_for_model(&self, store: &Store, model_id: i64, slot: ConversationId) -> Result<Arc<dyn Engine>>`: local models only; the context request is the one a new page would get (`crate::commands::settings::context_request(store, None)`); a missing file or row returns `AppError::EngineUnavailable(msg_unavailable(name))`; it never uses the remote engine or the dev model path except as `engine_for` does for the dev model. It shares `ensure`, so the "refused while another slot holds the engine" rule applies unchanged, with `slot` as the allowed user.
  - To avoid two copies of the load logic, extract the part of `engine_for_as` that follows `resolve` into one private method both callers use.
- Audit rule: every place that treats a slot key as a page id must skip or handle `COMPARE_SLOT` (a lookup of page -1 must never error out the caller). `library::delete_model` is refused while a comparison is running with that model; the message is `"A comparison is using this model. Wait for it to finish, then try again."` (constant `MSG_COMPARE_USING_MODEL` in `compare/mod.rs`).

- [ ] **Step 1: Write the failing tests** in `router_tests.rs` (using the existing fake launcher and engines):
  - `compare_never_unloads_a_model_a_page_is_writing_with`: page 1 holds its slot streaming with model 1; `engine_for_model(model 2, COMPARE_SLOT)` returns `MSG_SWITCH_BUSY`; the page's engine is untouched.
  - `a_page_never_unloads_the_model_a_comparison_is_writing_with`: the comparison holds `COMPARE_SLOT` with model 2 loaded; a page needing model 1 gets `MSG_SWITCH_BUSY`.
  - `compare_switches_models_between_its_own_sides`: with only `COMPARE_SLOT` holding the engine, `engine_for_model(1)` then `engine_for_model(2)` succeeds and loads each once.
  - `engine_for_model_refuses_a_missing_file_plainly`.
  - In `library` tests: `delete_model_refused_while_a_comparison_runs_with_it`, and `slot_readers_tolerate_the_compare_slot` (call each audited reader with the compare slot reserved and assert no error).
- [ ] **Step 2: Run** `cargo test --lib router compare_slot delete_model`. Expected: FAIL.
- [ ] **Step 3: Implement** the constant, the extraction, `engine_for_model` and the audit fixes.
- [ ] **Step 4: Run** the full `cargo test` for `src-tauri`. Expected: PASS (nothing from Plan 2 regresses).
- [ ] **Step 5: Commit** `feat(engine): let a comparison borrow the local engine without cutting off a page`.

---

### Task 4: The comparison run service and its events (risky: streaming, cancellation)

**Files:**
- Modify: `src-tauri/src/compare/mod.rs`
- Create: `src-tauri/src/compare/run.rs`

**Interfaces:**
- Consumes: `EngineRouter::engine_for_model`, `ActiveStreams::reserve(COMPARE_SLOT)`, `store::compare::*`, `store::presets::default_preset`, `chat::service::reply_max_tokens`, `Engine::{count_chat_tokens, context_size, stream}`, `store::models::get` and the same `last_used` update the chat service makes.
- Produces:
  - `CompareStream { session: CompareId, side: Side, kind: CompareStreamKind, text: Option<String> }` (`specta::Type`, camelCase; event name registered in `lib.rs` in Task 5), `CompareStreamKind { Loading, Token, Done, Error }`. `Loading` is sent before a side whose model is not the loaded one; `Error.text` is a plain sentence; **no event carries a model name or id**.
  - `pub struct CompareRun` handle: `start(ctx: RunCtx, id: CompareId, sides: Vec<Side>) -> Result<CompareRun>` reserves `COMPARE_SLOT` (`Busy` -> plain "A comparison is already running.") and spawns the task; `CompareRun::cancel(&self)`.
  - `RunCtx` holds `Arc<Store>`, `EngineRouter`, `Arc<ActiveStreams>`, and an `Arc<dyn Fn(CompareStream) + Send + Sync>` sink (tests pass a collector; the command passes the Tauri emitter).
  - The request for a side: messages are the preset's system prompt (only if non-empty) then the user prompt; `max_tokens = reply_max_tokens(ctx, prompt_tokens)` capped by `preset.max_tokens` as `chat::service` does; sampling from the default preset. A prompt that cannot fit returns `AppError::TooBig` before anything is stored or loaded.
  - Behaviour: sides run in the order given (A then B); each is set `Running`, then `Done` (full answer stored) or `Failed` (partial answer stored). The answer is saved at least every 2 seconds while streaming and on every end, so a crash loses at most that. The first failure or cancel stops the run; later sides stay `Pending`. The slot is released on every exit path.

- [ ] **Step 1: Write the failing tests** (fake engines and launcher as in `router_tests.rs`):
  - `runs_a_then_b_and_stores_both`: sink sees `Loading`(if switching), tokens for A, `Done` A, then B; both statuses `Done`, answers stored.
  - `failed_side_keeps_partial_and_blocks_vote`: B's engine errors after some tokens; B is `Failed` with the partial text, `Error` event carries only the plain message, `cast_vote` is refused, a re-run with `[Side::B]` completes B without touching A's answer.
  - `stop_keeps_the_partial_answer_and_frees_the_slot`: `cancel()` mid-A leaves A `Failed` with partial text, B `Pending`, and `reserve(COMPARE_SLOT)` works again.
  - `a_second_comparison_while_one_runs_is_refused_plainly`.
  - `events_never_contain_model_names`: with models named "Zebra-9B" and "Quokka-4B", no event text or debug string contains either.
  - `a_prompt_too_big_for_the_model_is_refused_before_loading`.
  - `the_second_model_loads_after_the_first_finishes`: the launcher saw model for A, then model for B, never both at once.
- [ ] **Step 2: Run** `cargo test --lib compare::run`. Expected: FAIL.
- [ ] **Step 3: Implement** `run.rs`. Use the same `mpsc` channel pattern the chat service uses around `Engine::stream`; do not copy its page-specific parts.
- [ ] **Step 4: Run** `cargo test --lib compare`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(compare): run two models one after the other and stream the answers`.

---

### Task 5: Commands, keep chatting, export

**Files:**
- Create: `src-tauri/src/commands/compare.rs`, `src-tauri/src/compare/keep.rs`
- Modify: `src-tauri/src/commands/mod.rs`, `src-tauri/src/lib.rs` (collect the commands and the `CompareStream` event), `src-tauri/src/chat/export.rs` (`write_all`), `src-tauri/src/commands/privacy.rs` only if the export result needs a field (it should not)

**Interfaces:**
- Consumes: Tasks 1-4; `chat::titles::fallback(&str) -> String`; `store::conversations::{create_conversation, insert_message, NewMessage, set_engine_choice, EngineChoice}`; `store::presets::default_preset`.
- Produces (IPC; all errors plain):
  - `start_compare(prompt: String, category: Option<Category>, model_one: i64, model_two: i64) -> CompareId`. Refuses: empty prompt; prompt over 20,000 characters; the same model twice (`"Choose two different models to compare."`); a model that is not installed or whose file is missing (names the model: this is before any answer, so the name is already known to the person). Picks A/B at random (`getrandom`), creates the session, starts the run, returns at once.
  - `stop_compare(CompareId)`, `retry_compare(CompareId)` (runs every side not `Done`; refused for a voted session).
  - `get_compare(CompareId) -> CompareView { id, prompt, category, answer_a, answer_b, status_a, status_b, can_vote: bool, reveal: Option<Reveal> }` with `Reveal { name_a, name_b, verdict }` present only after the vote.
  - `list_compares() -> Vec<CompareSummary { id, prompt: String (first 120 characters), category, created_at, voted: bool, reveal: Option<Reveal> }`.
  - `vote_compare(CompareId, Verdict) -> Reveal` (refused unless both sides are `Done`; once only).
  - `delete_compare(CompareId)` (refused while that comparison runs).
  - `keep_chatting(CompareId, Side) -> ConversationId`: refused before the vote. Creates a page titled `titles::fallback(prompt)` whose model is the chosen side's model (`ModelKind::Local`, preset = default), containing the user prompt and the complete assistant answer (`model_id` set to that model), so it opens as an ordinary page. A model since deleted returns `"That model is no longer on this computer. Download it again to keep chatting with it."`
  - `leaderboard(category: Option<Category>) -> Board`, `dismiss_default_suggestion(model_id: i64)`.
  - Export: `export::write_all` additionally writes one `comparisons.<ext>` file into the export folder when at least one voted comparison exists. JSON format: an array of `{prompt, category, answerA, answerB, nameA, nameB, verdict, votedAt}` plus the overall board; Markdown format: the same as readable sections. Unvoted comparisons are listed with names omitted.

- [ ] **Step 1: Write the failing tests:**
  - `names_hidden_until_voted`: serialize `get_compare` and every `list_compares` entry before the vote and assert neither model's name or id appears; after the vote `reveal` carries both.
  - `start_refuses_same_model_and_missing_file`, plus an empty and an over-long prompt.
  - `vote_needs_both_answers`: refused with one side `Failed`; a second vote after a valid one is refused; a vote still works after one of the two models was deleted.
  - `keep_chatting_makes_a_normal_page_with_the_chosen_answer`: the page has the prompt and the answer, its model is the chosen model, it continues through `send_message` with the fake engine, and `keep_chatting` before the vote is refused.
  - `export_all_includes_comparisons`: JSON and Markdown both contain the prompt, both answers and both names for a voted session, and no file is written when there are none.
  - `bindings_are_current` regenerated and passing.
- [ ] **Step 2: Run** `cargo test --lib commands::compare compare::keep export`. Expected: FAIL.
- [ ] **Step 3: Implement.** Commands stay thin: validate, call the store or service, map errors. Emit `CompareStream` through the Tauri event the way `ChatStream` is emitted.
- [ ] **Step 4: Run** the full `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(compare): commands, keep chatting and export`.

---

### Task 6: The Compare view

**Files:**
- Create: `src/features/compare/Compare.tsx`, `CompareStart.tsx`, `AnswerPane.tsx`, `VoteBar.tsx`, `useCompare.ts`, `compare.css`, and a test file beside each component that has behaviour
- Modify: `src/app/Sidebar.tsx` (two quiet entries above Settings: "Compare" and "Leaderboard"), `src/App.tsx` (replace `inSettings` with a `view` of `"page" | "settings" | "compare" | "leaderboard"`; the page title bar shows the view's name), `src/dev/mockTauri.ts` (scenes `compare`, `compare-loading`, `compare-fail`, `compare-voted`, `compare-one-model`)

**Interfaces:**
- Consumes: `commands.libraryView()` (installed models), `commands.startCompare/stopCompare/retryCompare/getCompare/voteCompare/keepChatting`, `events.compareStream`, `App`'s `onManage("models")` and a new `onOpenPage(id)` to open the page `keepChatting` returns.
- Produces: `<Compare sessionId?: number onOpenPage={...} onManage={...} />`; `useCompare(id)` returning `{view, answers, loading, vote(verdict), retry(), stop()}`.

Behaviour to build:
- **Start:** two model pickers (the second excludes the first), a prompt box, an optional tag (Writing, Coding, Questions, or none), "Compare". With fewer than two installed models the view says "Compare needs two models on this computer" and offers a button that opens Settings at Models.
- **Running:** two panes labelled "Answer A" and "Answer B". Text streams into A; B shows "Waiting" then "Loading the second model" then streams. "Stop" is available. Each pane is a polite, throttled live region.
- **Failure:** a failed side shows its plain reason and "Try again"; the vote bar stays disabled with the reason ("Both answers have to finish before you can vote").
- **Vote:** four buttons, "A is better", "B is better", "Tie", "Both are bad", with keys `a`, `b`, `t`, `x` that are ignored while a text field has focus; the keys are shown in the labels. After the vote the model names appear on each pane, the chosen verdict is marked, and "Keep chatting with <name>" buttons appear (the winner's first), then "New comparison".
- **Reload:** opening a comparison by id shows exactly its saved state, including a half-finished one.

- [ ] **Step 1: Write the failing tests** (Vitest and Testing Library, `vi.mock` of bindings as the other features do):
  - `names_stay_hidden_until_the_vote_then_show`: no model name appears in the DOM or accessible names before `voteCompare` resolves; after, both do.
  - `vote_is_disabled_until_both_answers_finish_and_keyboard_works`: press `a` with focus outside a field after both finish and `voteCompare` is called with `"a"`; the same key typed in the prompt box does nothing.
  - `a_failed_side_offers_try_again_and_blocks_the_vote`.
  - `shows_the_loading_second_model_state`.
  - `fewer_than_two_models_explains_and_links_to_the_library`.
  - `keep_chatting_opens_the_new_page`.
  - `the_same_model_cannot_be_picked_twice` (the second picker omits the first choice).
- [ ] **Step 2: Run** `pnpm vitest run src/features/compare`. Expected: FAIL.
- [ ] **Step 3: Implement** the components and the `view` refactor; check each mock scene in the browser pane in both themes.
- [ ] **Step 4: Run** `pnpm tsc --noEmit`, `pnpm eslint .`, `pnpm prettier --check src`, `pnpm vitest run`. Expected: PASS; existing `App.test.tsx` updated for `view`.
- [ ] **Step 5: Commit** `feat(ui): blind compare view`.

---

### Task 7: Leaderboard, history and the suggestion

**Files:**
- Create: `src/features/leaderboard/Leaderboard.tsx`, `BoardTable.tsx`, `History.tsx`, `Suggestion.tsx`, `leaderboard.css`, tests beside them
- Modify: `src/App.tsx` (render the view; opening a history item switches to the Compare view with that id), `src/dev/mockTauri.ts` (scenes `board`, `board-empty`, `board-suggest`)

**Interfaces:**
- Consumes: `commands.leaderboard(category)`, `commands.listCompares()`, `commands.deleteCompare`, `commands.dismissDefaultSuggestion`, `commands.setDefaultModel(id)` (exists from Plan 2), `Board`, `CompareSummary`.
- Produces: `<Leaderboard onOpenCompare={(id) => ...} />`.

Behaviour to build:
- Four tabs (All, Writing, Coding, Questions) over a table: rank, model, rating, record as "W-L-T" with both-bad count in plain words. A removed model is listed greyed with "removed". Ratings are shown as whole numbers with one sentence saying what they mean ("A rating of 1000 is where every model starts. It only compares models you have judged yourself.").
- **Empty states:** no votes yet ("Compare two models and your votes will rank them here", with a button to Compare); a category with no votes; a single model.
- **Suggestion** (All tab only): "<name> has won most of your comparisons. Make it your default model?" with "Make default" (calls `setDefaultModel`, then reloads) and "Not now" (calls `dismissDefaultSuggestion`).
- **History:** "Your comparisons", newest first: the prompt's start, the tag, and once voted the two names and the verdict; unvoted ones say "Not voted yet". Each opens in Compare; "Delete" asks for confirmation and says the ratings will change.

- [ ] **Step 1: Write the failing tests:**
  - `shows_a_ranked_table_with_removed_models_greyed`.
  - `explains_empty_states_in_plain_words` (no votes, empty category, one model).
  - `suggestion_makes_the_default_or_stays_quiet`: "Make default" calls `setDefaultModel` with that id; "Not now" calls `dismissDefaultSuggestion`; no suggestion renders on a category tab.
  - `deleting_a_comparison_warns_that_ratings_change_and_reloads_the_board`.
  - `history_hides_names_for_unvoted_comparisons`.
- [ ] **Step 2: Run** `pnpm vitest run src/features/leaderboard`. Expected: FAIL.
- [ ] **Step 3: Implement**; check the mock scenes in both themes.
- [ ] **Step 4: Run** the TS checks as in Task 6. Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): leaderboard, history and the default-model suggestion`.

---

### Task 8: End-to-end path (written here, run in CI)

**Files:**
- Create: `e2e/compare.e2e.ts`
- Modify: `e2e/harness.ts` only if it cannot already register two models for the dev engine (the existing dev-model hook answers every page; a comparison needs two `models` rows pointing at the tiny test model)

**Interfaces:**
- Consumes: the e2e helpers and the dev model hook from Plan 1/2.

- [ ] **Step 1: Write the spec:** open Compare, pick two models, run a prompt, wait for both answers, press `a`, check names appear, press "Keep chatting with ...", check the new page contains the prompt and the answer, open the Leaderboard and check one vote is counted.
- [ ] **Step 2: Type-check it:** `pnpm tsc --noEmit -p e2e`. Expected: PASS.
- [ ] **Step 3: Record in the ledger** that it was not run here (Norton blocks the sidecar) and is first run by CI or the owner.
- [ ] **Step 4: Commit** `test(e2e): the compare path`.

---

## Spec coverage for Plan 3

| Spec §6.5 requirement | Task |
|---|---|
| One prompt to two installed models; A and B, names hidden until the vote | 4, 5, 6 |
| Verdicts: A better, B better, tie, both bad | 1, 2, 6 |
| Run one after the other with a clear loading state | 3, 4, 6 |
| Single-turn, own tables, separate from the conversation tree | 1 |
| "Keep chatting with this one" | 5, 6 |
| Ranking (Elo), Leaderboard page, per-category via tags | 2, 7 |
| Suggest switching the default after a few votes | 2, 7 |
| Stored locally and exportable | 1, 5 |
| §9 keyboard operation including the vote, live regions | 6 |
| §8.5 end-to-end compare path | 8 |

## Owner steps (cannot be done on the dev PC)

- Run one real comparison with two real models once the engine can run (Norton blocks the unsigned sidecar here): check that the second model loads, both answers stream, and the loading state reads well on the slow iGPU path.
- Judge the wording of the suggestion and the rating explanation with a few real votes.
