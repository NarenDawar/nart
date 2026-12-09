# Plan 3: Blind Compare Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person can send one prompt to two of their installed models, read the answers as A and B without knowing which model wrote which, vote, and see the names. "Keep chatting with this one" turns a result into a normal page. Past comparisons are kept and can be reopened.

**Architecture:** A new `compare` module (run service, keep-chatting) over two new tables. The run service takes the engine through a new `EngineRouter::engine_for_model` that reuses Plan 2's switch lock and stream-slot rules; a comparison holds one reserved slot, so it can never unload a model a page is writing with, and a page can never unload the model a comparison is writing with. Answers stream to the window as `CompareStream` events. The UI adds one view, Compare, beside Settings.

**Tech Stack:** Unchanged from Plan 2. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-11-27-local-chat-app-design.md` §6.5 (and §8.2, §8.4, §9 for accessibility, §8.5 for testing). **The owner dropped the leaderboard on 2026-12-09** (no ranking, ratings, categories or default-model suggestion); §6.5 in the spec is updated to say so. The votes are still stored: they drive the name reveal, "Keep chatting", and the history. The "Decisions" below are my calls on what the spec leaves to the builder; the owner may override any of them.

**Earlier plans:** Plan 1 (core), Plan 2 (library, presets, remote engine, passphrase, the name Nart), both merged to `main`. **Later:** Plan 4 (signing, updater, logo, landing page, README story, beta, the optional faster NVIDIA engine moved from Plan 2).

## Decisions (builder's calls under spec §6.5)

1. **Local models only.** Compare offers installed models on this computer, as the spec says. The remote engine is excluded, so a comparison never sends a prompt off the computer and needs no remote labelling.
2. **One model at a time, always.** Plan 2's router loads one local model at once. Answer A is written first, then the second model loads ("Loading the second model...") and writes B. Which model is A is chosen at random per comparison and stored, so a reload shows the same assignment and run order does not tell which is which.
3. **Same settings for both models:** the default preset's system prompt and sampling, so only the model differs.
4. **History lives in the Compare view** ("Earlier comparisons"), not in the page list. Deleting a comparison deletes its vote.
5. **Keep chatting** works after the vote, for either answer; the winner's button comes first (for a tie or "both bad", the A button comes first).
6. **A failed side blocks the vote.** If either model fails or is stopped, the comparison shows the plain reason and offers "Try again" for the unfinished side. No vote can be cast until both answers are complete.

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

1. **A model fails, is stopped, or the app closes mid-comparison.** The partial answer is kept, the side is marked failed with a plain reason, "Try again" re-runs only unfinished sides, and no vote is possible. Pinned in Task 3 (`failed_side_keeps_partial_and_blocks_vote`) and Task 1 (`restart_marks_running_sides_failed`).
2. **Names leaking before the vote** (in `get_compare`, `list_compares`, events or errors), including for an unvoted comparison reopened from history. Pinned in Task 4 (`names_hidden_until_voted`).
3. **Same model twice, fewer than two installed models, or a model deleted after the answers were written.** Same model and missing files are refused with plain reasons; a vote on a comparison whose model was since deleted still works. Pinned in Task 4 (`start_refuses_same_model_and_missing_file`, `vote_needs_both_answers`).
4. **Voting twice, voting before both answers finish, or a double click.** Exactly one vote is stored; the rest are refused. Pinned in Task 1 (`second_vote_is_refused`) and Task 4 (`vote_needs_both_answers`).

A fifth interaction is pinned in Task 2: a page writing a reply and a comparison share one local engine, and neither may unload the model the other is writing with.

---

## File Structure (new and changed)

```
src-tauri/src/
  store/migrations/004_compare.sql              # NEW: compare_sessions, compare_votes
  store/compare.rs                              # NEW: repository (sessions, votes)
  store/mod.rs                                  # + migration 004; running sides -> failed at open
  compare/
    mod.rs                                      # NEW: shared types, MSG_COMPARE_USING_MODEL
    run.rs                                      # NEW: run service (sequential A then B, events)
    keep.rs                                     # NEW: keep chatting
  chat/service.rs                               # + COMPARE_SLOT, audit of slot readers
  engine/router.rs                              # + engine_for_model
  chat/export.rs                                # + comparisons file in export_all
  commands/compare.rs                           # NEW (thin)
  lib.rs                                        # register commands + CompareStream event
src/features/compare/                           # NEW
  Compare.tsx, CompareStart.tsx, AnswerPane.tsx, VoteBar.tsx, History.tsx, useCompare.ts, compare.css
src/app/Sidebar.tsx, src/App.tsx                # + Compare entry and view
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
  - `Side { A, B }`, serde `"a"`/`"b"`. `Verdict { A, B, Tie, BothBad }`, serde `"a"`/`"b"`/`"tie"`/`"both_bad"`.
  - `SideStatus { Pending, Running, Done, Failed }`, serde lowercase.
  - `Session { id, prompt, model_a: i64, name_a: String, model_b: i64, name_b: String, answer_a: String, answer_b: String, status_a: SideStatus, status_b: SideStatus, created_at: i64, vote: Option<Verdict>, voted_at: Option<i64> }`
  - `create_session(store, prompt: &str, model_a: (i64, &str), model_b: (i64, &str)) -> Result<CompareId>` (the caller has already decided which model is A)
  - `get_session(store, CompareId) -> Result<Session>` (`AppError::NotFound` when absent)
  - `list_sessions(store) -> Result<Vec<Session>>` (newest first)
  - `set_side(store, CompareId, Side, status: SideStatus, answer: Option<&str>) -> Result<()>` (answer `None` leaves the text as it is)
  - `cast_vote(store, CompareId, Verdict) -> Result<()>` (refuses unless both sides are `Done`; refuses a second vote)
  - `delete_session(store, CompareId) -> Result<()>`
- Tables: `compare_sessions(id INTEGER PRIMARY KEY AUTOINCREMENT, prompt, model_a, name_a, model_b, name_b, answer_a DEFAULT '', answer_b DEFAULT '', status_a, status_b CHECK in the four statuses DEFAULT 'pending', created_at)` and `compare_votes(session_id INTEGER PRIMARY KEY REFERENCES compare_sessions(id) ON DELETE CASCADE, verdict CHECK in the four values, voted_at)`. Model ids carry **no foreign key**: deleting a model must not delete or block its comparisons; the name is stored as a snapshot.

- [ ] **Step 1: Write the failing tests** in `store/compare.rs`:
  - `second_vote_is_refused`: after one `cast_vote`, a second (same or different verdict) returns `Err`, and the stored vote is still the first.
  - `vote_refused_until_both_sides_done`: with side B `Running` or `Failed`, `cast_vote` is `Err` and nothing is stored.
  - `delete_removes_the_vote`: after `delete_session`, `get_session` is `NotFound` and the votes table is empty.
  - `restart_marks_running_sides_failed`: a session with `Running`/`Pending` sides, after the store is dropped and reopened (`testutil::open` on the same dir and key), reads `Failed` for those sides and keeps their partial `answer_*`; a `Done` side stays `Done`.
  - `deleting_a_model_keeps_its_comparisons`: after removing the models row, `get_session` still returns the stored names.
  - `plan2_database_migrates_to_004`: a database at migration 003 (build it by running only the first three migrations, as `plan1_database_migrates_without_loss` does) opens, gains both tables, and keeps its conversations.
- [ ] **Step 2: Run** `cargo test --lib compare` in `src-tauri`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement** the migration, the module and the open-time reset. `cast_vote` checks both statuses and inserts in one transaction; the primary key on `session_id` is the backstop for a double click.
- [ ] **Step 4: Run** `cargo test --lib compare store::`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(compare): migration 004 and the comparison repository`.

---

### Task 2: One engine, two kinds of user (risky: engine lifetime)

**Files:**
- Create: `src-tauri/src/compare/mod.rs` (declares `run`, `keep`, defines `MSG_COMPARE_USING_MODEL`)
- Modify: `src-tauri/src/lib.rs` (`pub mod compare;`), `src-tauri/src/chat/service.rs` (add `pub const COMPARE_SLOT: ConversationId = ConversationId(-1);` and audit), `src-tauri/src/engine/router.rs` (`engine_for_model`), `src-tauri/src/engine/router_tests.rs`, and any reader of `ActiveStreams` the audit finds (start from `active_conversations`, `mark_engine`, the delete-all drain, `library::delete_model`).

**Interfaces:**
- Consumes: `ActiveStreams::reserve(self: &Arc<Self>, ConversationId) -> Result<StreamGuard>` (the guard exposes `cancel: CancellationToken`).
- Produces:
  - `COMPARE_SLOT`: a comparison reserves this id. Real page ids are positive, so it cannot collide; a second concurrent comparison gets `AppError::Busy`.
  - `EngineRouter::engine_for_model(&self, store: &Store, model_id: i64, slot: ConversationId) -> Result<Arc<dyn Engine>>`: local models only; the context request is the one a new page would get (`crate::commands::settings::context_request(store, None)`); a missing file or row returns `AppError::EngineUnavailable(msg_unavailable(name))`; it never uses the remote engine. It shares `ensure`, so the "refused while another slot holds the engine" rule applies unchanged, with `slot` as the allowed user.
  - To avoid two copies of the load logic, extract the part of `engine_for_as` that follows `resolve` into one private method both callers use.
- Audit rule: every place that treats a slot key as a page id must skip or handle `COMPARE_SLOT` (a lookup of page -1 must never error out the caller). `library::delete_model` is refused while a comparison is running with that model; the message is `MSG_COMPARE_USING_MODEL = "A comparison is using this model. Wait for it to finish, then try again."`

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

### Task 3: The comparison run service and its events (risky: streaming, cancellation)

**Files:**
- Create: `src-tauri/src/compare/run.rs`

**Interfaces:**
- Consumes: `EngineRouter::engine_for_model`, `ActiveStreams::reserve(COMPARE_SLOT)`, `store::compare::*`, `store::presets::default_preset`, `chat::service::reply_max_tokens`, `Engine::{count_chat_tokens, context_size, stream}`, `store::models::get` and the same `last_used` update the chat service makes.
- Produces:
  - `CompareStream { session: CompareId, side: Side, kind: CompareStreamKind, text: Option<String> }` (`specta::Type`, camelCase; event registered in `lib.rs` in Task 4), `CompareStreamKind { Loading, Token, Done, Error }`. `Loading` is sent before a side whose model is not the loaded one; `Error.text` is a plain sentence; **no event carries a model name or id**.
  - `CompareRun::start(ctx: RunCtx, id: CompareId, sides: Vec<Side>) -> Result<CompareRun>` reserves `COMPARE_SLOT` (`Busy` becomes the plain "A comparison is already running.") and spawns the task; `CompareRun::cancel(&self)`.
  - `RunCtx` holds `Arc<Store>`, `EngineRouter`, `Arc<ActiveStreams>`, and an `Arc<dyn Fn(CompareStream) + Send + Sync>` sink (tests pass a collector; the command passes the Tauri emitter).
  - The request for a side: messages are the preset's system prompt (only if non-empty) then the user prompt; `max_tokens = reply_max_tokens(ctx, prompt_tokens)` capped by `preset.max_tokens` as `chat::service` does; sampling from the default preset. A prompt that cannot fit returns `AppError::TooBig` before anything is stored or loaded.
  - Behaviour: sides run in the order given (A then B); each is set `Running`, then `Done` (full answer stored) or `Failed` (partial answer stored). The answer is saved at least every 2 seconds while streaming and on every end, so a crash loses at most that. The first failure or cancel stops the run; later sides stay `Pending`. The slot is released on every exit path.

- [ ] **Step 1: Write the failing tests** (fake engines and launcher as in `router_tests.rs`):
  - `runs_a_then_b_and_stores_both`: sink sees `Loading` (if switching), tokens for A, `Done` A, then B; both statuses `Done`, answers stored.
  - `failed_side_keeps_partial_and_blocks_vote`: B's engine errors after some tokens; B is `Failed` with the partial text, the `Error` event carries only the plain message, `cast_vote` is refused, a re-run with `[Side::B]` completes B without touching A's answer.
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

### Task 4: Commands, keep chatting, export

**Files:**
- Create: `src-tauri/src/commands/compare.rs`, `src-tauri/src/compare/keep.rs`
- Modify: `src-tauri/src/commands/mod.rs`, `src-tauri/src/lib.rs` (collect the commands and the `CompareStream` event), `src-tauri/src/chat/export.rs` (`write_all`)

**Interfaces:**
- Consumes: Tasks 1-3; `chat::titles::fallback(&str) -> String`; `store::conversations::{create_conversation, insert_message, NewMessage, set_engine_choice, EngineChoice}`; `store::presets::default_preset`.
- Produces (IPC; all errors plain):
  - `start_compare(prompt: String, model_one: i64, model_two: i64) -> CompareId`. Refuses: empty prompt; prompt over 20,000 characters; the same model twice (`"Choose two different models to compare."`); a model that is not installed or whose file is missing (names the model: this is before any answer, so the name is already known to the person). Picks A/B at random (`getrandom`), creates the session, starts the run, returns at once.
  - `stop_compare(CompareId)`, `retry_compare(CompareId)` (runs every side not `Done`; refused for a voted session).
  - `get_compare(CompareId) -> CompareView { id, prompt, answer_a, answer_b, status_a, status_b, can_vote: bool, reveal: Option<Reveal> }` with `Reveal { name_a, name_b, verdict }` present only after the vote.
  - `list_compares() -> Vec<CompareSummary { id, prompt: String (first 120 characters), created_at, voted: bool, reveal: Option<Reveal> }`.
  - `vote_compare(CompareId, Verdict) -> Reveal` (refused unless both sides are `Done`; once only).
  - `delete_compare(CompareId)` (refused while that comparison runs).
  - `keep_chatting(CompareId, Side) -> ConversationId`: refused before the vote. Creates a page titled `titles::fallback(prompt)` whose model is the chosen side's model (`ModelKind::Local`, preset = default), containing the user prompt and the complete assistant answer (`model_id` set to that model), so it opens as an ordinary page. A model since deleted returns `"That model is no longer on this computer. Download it again to keep chatting with it."`
  - Export: `export::write_all` additionally writes one `comparisons.<ext>` file into the export folder when at least one voted comparison exists. JSON: an array of `{prompt, answerA, answerB, nameA, nameB, verdict, votedAt}`; Markdown: the same as readable sections. Unvoted comparisons are left out.

- [ ] **Step 1: Write the failing tests:**
  - `names_hidden_until_voted`: serialize `get_compare` and every `list_compares` entry before the vote and assert neither model's name or id appears; after the vote `reveal` carries both.
  - `start_refuses_same_model_and_missing_file`, plus an empty and an over-long prompt.
  - `vote_needs_both_answers`: refused with one side `Failed`; a second vote after a valid one is refused; a vote still works after one of the two models was deleted.
  - `keep_chatting_makes_a_normal_page_with_the_chosen_answer`: the page has the prompt and the answer, its model is the chosen model, it continues through `send_message` with the fake engine, and `keep_chatting` before the vote is refused.
  - `export_all_includes_voted_comparisons`: JSON and Markdown both contain the prompt, both answers and both names for a voted session, and no file is written when there are none.
  - `bindings_are_current` regenerated and passing.
- [ ] **Step 2: Run** `cargo test --lib commands::compare compare::keep export`. Expected: FAIL.
- [ ] **Step 3: Implement.** Commands stay thin: validate, call the store or service, map errors. Emit `CompareStream` through the Tauri event the way `ChatStream` is emitted.
- [ ] **Step 4: Run** the full `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(compare): commands, keep chatting and export`.

---

### Task 5: The Compare view and history

**Files:**
- Create: `src/features/compare/Compare.tsx`, `CompareStart.tsx`, `AnswerPane.tsx`, `VoteBar.tsx`, `History.tsx`, `useCompare.ts`, `compare.css`, and a test file beside each component that has behaviour
- Modify: `src/app/Sidebar.tsx` (one quiet "Compare" entry above Settings), `src/App.tsx` (replace `inSettings` with a `view` of `"page" | "settings" | "compare"`; the page title bar shows the view's name), `src/dev/mockTauri.ts` (scenes `compare`, `compare-loading`, `compare-fail`, `compare-voted`, `compare-one-model`)

**Interfaces:**
- Consumes: `commands.libraryView()` (installed models), `commands.startCompare/stopCompare/retryCompare/getCompare/voteCompare/keepChatting/listCompares/deleteCompare`, `events.compareStream`, `App`'s `onManage("models")` and a new `onOpenPage(id)` to open the page `keepChatting` returns.
- Produces: `<Compare sessionId?: number onOpenPage={...} onManage={...} />`; `useCompare(id)` returning `{view, answers, loading, vote(verdict), retry(), stop()}`.

Behaviour to build:
- **Start:** two model pickers (the second excludes the first), a prompt box, "Compare". With fewer than two installed models the view says "Compare needs two models on this computer" and offers a button that opens Settings at Models.
- **Running:** two panes labelled "Answer A" and "Answer B". Text streams into A; B shows "Waiting" then "Loading the second model" then streams. "Stop" is available. Each pane is a polite, throttled live region.
- **Failure:** a failed side shows its plain reason and "Try again"; the vote bar stays disabled with the reason ("Both answers have to finish before you can vote").
- **Vote:** four buttons, "A is better", "B is better", "Tie", "Both are bad", with keys `a`, `b`, `t`, `x` that are ignored while a text field has focus; the keys are shown in the labels. After the vote the model names appear on each pane, the chosen verdict is marked, and "Keep chatting with <name>" buttons appear (winner first), then "New comparison".
- **Earlier comparisons:** below the start form, newest first: the prompt's start and, once voted, the two names and the verdict; unvoted ones say "Not voted yet" with no names. Each opens in the same view with its saved state, including a half-finished one; "Delete" asks first.

- [ ] **Step 1: Write the failing tests** (Vitest and Testing Library, `vi.mock` of bindings as the other features do):
  - `names_stay_hidden_until_the_vote_then_show`: no model name appears in the DOM or accessible names before `voteCompare` resolves; after, both do.
  - `vote_is_disabled_until_both_answers_finish_and_keyboard_works`: press `a` with focus outside a field after both finish and `voteCompare` is called with `"a"`; the same key typed in the prompt box does nothing.
  - `a_failed_side_offers_try_again_and_blocks_the_vote`.
  - `shows_the_loading_second_model_state`.
  - `fewer_than_two_models_explains_and_links_to_the_library`.
  - `keep_chatting_opens_the_new_page`.
  - `the_same_model_cannot_be_picked_twice` (the second picker omits the first choice).
  - `history_hides_names_for_unvoted_comparisons_and_confirms_delete`.
- [ ] **Step 2: Run** `pnpm vitest run src/features/compare`. Expected: FAIL.
- [ ] **Step 3: Implement** the components and the `view` refactor; check each mock scene in the browser pane in both themes.
- [ ] **Step 4: Run** `pnpm tsc --noEmit`, `pnpm eslint .`, `pnpm prettier --check src`, `pnpm vitest run`. Expected: PASS; existing `App.test.tsx` updated for `view`.
- [ ] **Step 5: Commit** `feat(ui): blind compare view`.

---

### Task 6: End-to-end path (written here, run in CI)

**Files:**
- Create: `e2e/compare.e2e.ts`
- Modify: `e2e/harness.ts` only if it cannot already register two models for the dev engine (the existing dev-model hook answers every page; a comparison needs two `models` rows pointing at the tiny test model)

**Interfaces:**
- Consumes: the e2e helpers and the dev model hook from Plan 1/2.

- [ ] **Step 1: Write the spec:** open Compare, pick two models, run a prompt, wait for both answers, press `a`, check names appear, press "Keep chatting with ...", check the new page contains the prompt and the answer, reopen Compare and check the comparison is listed under earlier comparisons.
- [ ] **Step 2: Type-check it:** `pnpm tsc --noEmit -p e2e`. Expected: PASS.
- [ ] **Step 3: Record in the ledger** that it was not run here (Norton blocks the sidecar) and is first run by CI or the owner.
- [ ] **Step 4: Commit** `test(e2e): the compare path`.

---

## Spec coverage for Plan 3

| Spec §6.5 requirement | Task |
|---|---|
| One prompt to two installed models; A and B, names hidden until the vote | 3, 4, 5 |
| Verdicts: A better, B better, tie, both bad | 1, 5 |
| Run one after the other with a clear loading state | 2, 3, 5 |
| Single-turn, own tables, separate from the conversation tree | 1 |
| "Keep chatting with this one" | 4, 5 |
| Stored locally and exportable | 1, 4 |
| Ranking, Leaderboard page, categories, default-model suggestion | **Dropped by the owner, 2026-12-09** |
| §9 keyboard operation including the vote, live regions | 5 |
| §8.5 end-to-end compare path | 6 |

## Owner steps (cannot be done on the dev PC)

- Run one real comparison with two real models once the engine can run (Norton blocks the unsigned sidecar here): check that the second model loads, both answers stream, and the loading state reads well on the slow iGPU path.
