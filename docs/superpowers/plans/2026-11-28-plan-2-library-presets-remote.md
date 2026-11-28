# Plan 2: Library, Presets, Passphrase, Remote Engine Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Nart grows past its first model. People can browse, size up and download more models (curated or from Hugging Face). Each page gets its own model and preset, and the data can sit behind a passphrase. A weak PC can borrow a bigger model from a remote llama-server, starting with a free Kaggle T4 x2 notebook. Remote use is always opt-in, labelled and logged.

**Architecture:** This builds on Plan 1's modules.
- A new `library` module (catalog, fit estimate, Hugging Face search, model registry) sits beside `catalog.rs` and `store/models.rs`.
- A `presets` store module feeds sampling parameters into `ChatRequest`.
- An engine router in `AppState` picks the engine for each page: the local sidecar with that page's model, or a `RemoteEngine`. `RemoteEngine` speaks llama-server's HTTP API, but only through `NetDoor`, which gains a logged streaming POST.
- Passphrase mode adds a locked startup state ahead of `Store::open_or_create`.

**Tech Stack:** The same as Plan 1, plus `argon2` (Argon2id) and `base64` (connection code). The Kaggle notebook is Python: Jupyter, a CUDA llama.cpp build, and a tunnel.

**Spec:** `docs/superpowers/specs/2026-11-27-local-chat-app-design.md` (parent) and `docs/superpowers/specs/2026-11-28-plan-2-design.md` (this plan's design, including §7 calls). Read both.

**Later plans (not this one):** Plan 3 is compare + leaderboard. Plan 4 is signing, the updater, the logo, the landing page, the README story, and the beta.

## Global Constraints

- **Internal identity never changes.** The bundle identifier stays `dev.localchat.app`, the data folder stays `localchat`, the credential entry stays `dev.localchat.app` / `db-key`, and the Rust package stays `localchat`. The display name is **"Nart"**, set in `src-tauri/src/brand.rs` and `src/brand.ts` only.
- **No outbound call except through `net::NetDoor`.** That includes remote-engine traffic. `scripts/check-no-direct-http.ps1` keeps passing with `engine/llama.rs` as the only other `reqwest` user (localhost only). The CSP stays byte-exact as in Plan 1.
- **New `Purpose` labels must be plain:** `RemoteEngine` → "Remote engine", `EngineDownload` → "Downloading the faster engine".
- **Remote is opt-in, per page, and visible.**
  - A new page always uses the local default model.
  - A remote page shows "Replies come from your remote engine, not this computer".
  - The status bar never says "On this computer only" while a remote request is in flight.
  - Nothing ever falls back silently from remote to local or the reverse.
- **The remote connection secret lives only in the encrypted database,** never in settings JSON, logs, the network log or error text.
- **Remote URLs must be `https://`,** except `http://` to private LAN addresses (10/8, 172.16/12, 192.168/16, 169.254/16, `*.local`), which gets a visible warning. `http://` to any public host is refused.
- **In-app copy:** plain language, no em dashes, notebook voice (a conversation is a "page"). Errors name the problem and the recovery.
- **Every UI task reads `~/.claude/skills/impeccable/reference/craft-floor.md` first.** It is guidance only; never run the `impeccable` CLI. Use tokens from `src/design/tokens.css` only, check both themes, and avoid AI-made tells. Motion is 150–250 ms and honors reduced motion.
- **Schema changes are numbered migrations** (`002_…sql` and on) with tests. An existing Plan 1 database must open and migrate without data loss.
- **Rust:** `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`. **TS:** typecheck, ESLint and Prettier must be clean. Regenerate `src/ipc/bindings.ts` with tauri-specta after any command change.
- **Windows build:** put Strawberry Perl first on PATH. Don't launch the real engine or the app, because Norton kills the unsigned sidecar on the dev PC. Use the mock IPC mode (`MOSS_MOCK_IPC=1`) for screenshots. Live checks that need the engine are listed as owner steps or CI.
- **Models:** use cheap models for mechanical tasks. Use the most capable model only for tasks marked **(risky)**.
- **Commits** end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never commit `docs/HANDOFF.md`.

## Review Focus

1. **The remote engine disappears mid-reply** (the Kaggle session ends, or the tunnel drops). The partial reply is kept and marked interrupted, and the page offers a one-click "switch this page to a model on this computer" that adds a transcript marker. Local pages are unaffected. Pinned in Task 11 (`remote_drop_marks_interrupted_and_offers_local`).
2. **The app crashes while switching passphrase mode.** On the next launch the database opens with either the old or the new key, and nothing is lost. Pinned in Task 13 (`rekey_crash_at_each_step_recovers`).
3. **A pasted connection code is malformed, forged, or points at an http public host.** It is refused before any request, with a plain reason, and no secret is stored. Pinned in Task 12 (`connection_code_rejects_bad_input`).
4. **A page's model was deleted, or its remote engine was forgotten.** The page still opens and shows its history, says plainly which model is missing, and offers a working choice. It never crashes or quietly uses another model. Pinned in Task 8 (`page_with_missing_model_offers_choice`).
5. **An imported preset or a Hugging Face result has out-of-range or hostile values** (huge max tokens, negative temperature, a path-like file name). Validation refuses them, nothing is saved, and the downloader never writes outside the model folder. Pinned in Task 5 (`preset_import_rejects_out_of_range`) and Task 7 (`hf_file_name_cannot_escape_model_dir`).

---

## File Structure (new and changed)

```
src-tauri/src/
  brand.rs                          # "Nart"
  logging.rs                        # NEW: rotating release log in the data folder
  library/                          # NEW
    mod.rs                          # catalog view + fit badges
    fit.rs                          # fit estimate (spec §6.4.1)
    hf.rs                           # Hugging Face search via NetDoor
  store/
    migrations/002_library_presets_remote.sql   # NEW
    presets.rs                      # NEW
    remote.rs                       # NEW: remote_engines repo (secret encrypted at rest by SQLCipher)
    models.rs                       # + last_used, model folder
    passphrase.rs                   # NEW: Argon2id, mode marker, rekey
  net/mod.rs                        # + post_stream / post_json for remote, purposes
  engine/
    router.rs                       # NEW: per-page engine choice (local model / remote)
    remote.rs                       # NEW: RemoteEngine (llama-server API over NetDoor)
    remote_code.rs                  # NEW: connection code parse/format ("nart1:")
    sidecar.rs, llama.rs            # idle-timeout fix; model switch
  commands/ library.rs, presets.rs, remote.rs, passphrase.rs   # NEW (thin)
src/features/
  library/ (Library.tsx, ModelCard.tsx, HfSearch.tsx)          # NEW
  presets/ (PresetEditor.tsx, PresetList.tsx)                  # NEW
  chat/ModelPicker.tsx, chat/SwitchMarker.tsx                  # NEW
  remote/ (RemoteSettings.tsx, RemoteLabel.tsx)                # NEW
  unlock/UnlockScreen.tsx, settings/PassphraseControls.tsx     # NEW
remote/kaggle/ nart-remote-engine.ipynb, README.md, connection-code.md   # NEW
```

---

### Task 1: The name Nart

**Model:** cheap.

**Files:** Modify `src-tauri/src/brand.rs`, `src/brand.ts`, `src-tauri/tauri.conf.json` (`productName`, window `title`, NSIS display name), `README.md`, and every test or copy string that says "Moss". Leave internal palette/class names alone.

- [ ] **Step 1:** Change the brand tests first: `assert_eq!(APP_NAME, "Nart")` in `brand.rs`, plus the TS tests that render the name (`FirstRun.test.tsx`, `DataControls.test.tsx`). Run them and see them FAIL.
- [ ] **Step 2:** Set the constants. Then `rg -n "Moss" src src-tauri/src src-tauri/tauri.conf.json README.md e2e` and replace user-visible occurrences. `identifier` stays `dev.localchat.app`. The installer file name becomes `Nart_<ver>_x64-setup.exe`.
- [ ] **Step 3:** Run the full checks. Expected: PASS. `rg "Moss"` shows only internal names, such as the `MOSS_*` dev env vars, which stay.
- [ ] **Step 4:** Commit `chore(brand): rename the app to Nart`.

### Task 2: Release log, raw causes and an honest status bar

**Model:** standard.

**Files:** Create `src-tauri/src/logging.rs`. Modify `lib.rs`, `error.rs` (a `log_detail()` helper), the `eprintln!` call sites, `commands/privacy.rs` (a `net_activity_now` command), and `src/app/useNetActivity.ts`.

**Interfaces:**
- Produces: `logging::init(data_dir: &Path)`. It writes `nart.log` in the data folder, rotates at 1 MB, and keeps 3 files.
- Produces: `logging::log(level, &str)`, which every former `eprintln!` uses. Never log file contents, message text, keys or connection codes.
- Produces: the command `net_activity_now() -> u32`.

- [ ] **Step 1:** Write the failing tests:
  - `log_rotates_at_cap`: writing more than 1 MB leaves at most 3 files.
  - `app_error_logs_raw_cause`: `AppError::Database("database is locked")` logs the raw text while its `Display` stays plain.
  - TS `status bar starts from the current activity count`: `net_activity_now` returns 1, so the bar doesn't say "On this computer only".
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement. Logs use `{e:?}` or `log_detail()`. In release, logging is the only diagnostic sink. Debug builds also mirror logs to stderr.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(logging): rotating release log and honest activity snapshot`.

### Task 3: Don't restart a slow server mid-prompt (risky)

**Model:** most capable.

**Files:** Modify `src-tauri/src/engine/llama.rs` and `engine/sidecar.rs`.

**Interfaces:** These are behaviour changes only. `report_hang` fires only after the first token has arrived, or after prompt progress reports that the prompt is fully processed. On the processor-only path (`-ngl 0`), pass `-b 256 -ub 256` so progress events arrive often. The idle timeout keeps counting real silence after generation has started.

- [ ] **Step 1:** Write the failing tests, using a scripted local HTTP fake:
  - `slow_prompt_without_tokens_is_not_a_hang`: progress events are 90 s apart while the prompt is processed, then tokens arrive. Expected: no `report_hang` and the reply completes.
  - `silence_after_tokens_is_a_hang`: tokens arrive, then 61 s of silence. Expected: `report_hang` fires and the reply shows `MSG_INTERRUPTED`.
  - `cpu_path_uses_small_batches`: `server_args` with `-ngl 0` contains `-b 256 -ub 256`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `fix(engine): only treat silence after tokens as a hang`.

### Task 4: Migration 002 (risky: data)

**Model:** standard. The review uses the most capable model.

**Files:** Create `src-tauri/src/store/migrations/002_library_presets_remote.sql`. Modify `store/mod.rs` (register it), `store/models.rs`, and `store/conversations.rs` (new columns in reads and writes).

**Interfaces (schema):**
- `presets(id INTEGER PK, name TEXT UNIQUE NOT NULL, builtin INTEGER NOT NULL, system_prompt TEXT NOT NULL, temperature REAL, top_p REAL, top_k INTEGER, min_p REAL, repeat_penalty REAL, max_tokens INTEGER, context_size INTEGER, created_at, updated_at)`.
  - Seed three built-in rows: "Balanced" (temp 0.7, top_p 0.9), "Precise" (temp 0.2, top_p 0.8) and "Creative" (temp 1.0, top_p 0.95).
  - The other seed values are the builder's call, and must be within the ranges in Task 5.
- `remote_engines(id INTEGER PK, label TEXT NOT NULL, url TEXT NOT NULL, secret TEXT NOT NULL, last_model TEXT, last_context INTEGER, created_at)`.
- `conversations` gains:
  - `model_kind TEXT NOT NULL DEFAULT 'local' CHECK (model_kind IN ('local','remote'))`
  - `remote_engine_id INTEGER REFERENCES remote_engines(id) ON DELETE SET NULL`
  - `remote_model TEXT`
  - The existing `model_id` and `preset_id` columns are used as they are.
- `messages` gains a nullable `marker TEXT`. Switch markers are messages with role `system`, a fixed content, and `marker` set to JSON such as `{"switch":"model","to":"Qwen3.5 9B","where":"remote"}`. Prompt assembly skips marker rows.
- `models` gains `last_used INTEGER`.
- Settings key `model_dir` (optional string).

- [ ] **Step 1:** Write the failing tests:
  - `plan1_database_migrates_without_loss`: build a DB with 001 only, add pages, messages, attachments and a condensation, migrate, and check that every row survives and the new columns have their defaults.
  - `builtin_presets_seeded_once`: migrating twice leaves exactly 3 built-in presets.
  - `marker_rows_are_skipped_by_assembly`.
  - `deleting_remote_engine_nulls_page_reference`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(store): migration 002 for library, presets and remote engines`.

### Task 5: Presets

**Model:** standard.

**Files:** Create `src-tauri/src/store/presets.rs` and `commands/presets.rs`. Modify `engine/mod.rs` (`ChatRequest` gains `top_k: Option<u32>`, `min_p: Option<f32>`, `repeat_penalty: Option<f32>`), `engine/llama.rs` (send them), `chat/service.rs` (build the request from the page's preset), and `commands/settings.rs`. Plan 1's `context_override` becomes the **fallback** used when a preset has no `context_size`. Record this as a ruling.

**Interfaces:**
- `list_presets() -> Vec<Preset>`
- `save_preset(p: PresetInput) -> Preset` (create or update; built-in presets can't be edited)
- `duplicate_preset(id) -> Preset`
- `delete_preset(id)`, which is refused for built-in presets and for presets in use. Pages using a deleted preset fall back to "Balanced" with a marker.
- `export_preset(id, dest)`, which writes `.json` only, through the save dialog. UNC and device paths are refused, reusing the attachments check.
- `import_preset(path) -> Preset`.
- `set_page_preset(conversation_id, preset_id)`, which adds a marker message.
- Allowed ranges:
  - temperature 0–2
  - top_p 0–1
  - top_k 0–200
  - min_p 0–1
  - repeat_penalty 1–2
  - max_tokens 16 – `reply_reserve` cap
  - context_size 512–131072, or null
  - system_prompt at most 8,000 characters
  - name 1–60 characters

- [ ] **Step 1:** Write the failing tests:
  - `preset_import_rejects_out_of_range`: temperature 5 and a 100 KB prompt are each refused with plain text, and nothing is saved.
  - `builtin_presets_cannot_be_edited_or_deleted`.
  - `page_request_uses_its_preset`: Precise gives temperature 0.2 in the `ChatRequest`.
  - `preset_switch_adds_marker`.
  - `export_import_round_trip`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(presets): built-in and custom presets per page`.

### Task 6: Library backend: catalog, fit badges, installed models

**Model:** standard.

**Files:** Create `src-tauri/src/library/{mod.rs,fit.rs}` and `commands/library.rs`. Modify `catalog/models.json`: add 4 to 6 curated entries (small, mid and large; Apache-2.0 / MIT / permissive only). Each entry is pinned to a 40-hex revision, with sha256 and size taken from the Hugging Face API and never guessed. Also modify `catalog.rs` (the default and fallback roles stay as they are, and other entries get the role `"library"`) and `store/models.rs`.

**Interfaces:**
- `library_view() -> LibraryView { catalog: Vec<LibraryEntry>, installed: Vec<InstalledView>, model_dir: String }`.
  - `LibraryEntry { model: ModelCard, badge: Fit, est_tokens_per_sec: Option<f32>, installed: bool }`.
  - `enum Fit { RunsWell, RunsSlowly, TooBig }`. The labels are exactly "Runs well", "Runs, but slowly" and "Too big for this PC".
- `fit::estimate(file_bytes, ctx_tokens, params_b, hw: &HardwareInfo, calibration: Option<Calibration>) -> (Fit, Option<f32>)`. It uses `model_memory()` from Plan 1 (total RAM minus `OS_RESERVE`, plus discrete VRAM). The KV cache estimate is a function of context size. Speed scales from the calibration's measured tokens per second by the ratio of parameter counts. The thresholds are named constants.
- `download_library_model(id)` reuses Plan 1's download path and events.
- `delete_model(id)` is refused for the model a page is currently using in a running stream. Otherwise it deletes the file and the registry row, and pages pointing at the model see Review Focus #4.
- `set_default_model(id)`.
- `set_model_dir(path)` moves existing model files to the new folder. It refuses UNC paths and needs enough free space; if the move fails, everything stays where it was.

- [ ] **Step 1:** Write the failing tests:
  - `fit_runs_well_small_model_16gb`.
  - `fit_too_big_when_over_model_memory`.
  - `fit_slow_when_estimated_under_threshold`.
  - `fit_without_calibration_has_no_speed`.
  - `catalog_entries_are_pinned_and_unique`: every URL contains a 40-hex revision, and ids are unique.
  - `delete_model_refused_while_streaming`.
  - `set_model_dir_moves_files_or_changes_nothing`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(library): curated catalog, fit badges and installed models`.

### Task 7: Hugging Face search and download

**Model:** standard. The review uses the most capable model.

**Files:** Create `src-tauri/src/library/hf.rs`. Modify `commands/library.rs`.

**Interfaces:**
- `hf_search(query: String) -> Vec<HfRepo { repo, downloads, likes, license: Option<String> }>`. It calls `https://huggingface.co/api/models?search=<q>&filter=gguf&limit=20` through `NetDoor` with `Purpose::HuggingFaceSearch`. The query is URL-encoded and capped at 100 characters.
- `hf_files(repo) -> Vec<HfFile { file, size, quant, sha256 }>`. It reads from the repo's tree API at the current commit. The file is pinned to that commit's 40-hex revision before downloading. Only `.gguf` files are listed, and split or multi-part files are skipped, with a plain note.
- `hf_download(repo, file, revision)` downloads into `model_dir` with the checksum from the API.
  - The file name is sanitised: a basename only, no `..`, no separators, ending in `.gguf`.
  - The license is shown before downloading. An unknown license gets a plain warning.
- The fit badge is computed from size, `fit::estimate`, and parameters parsed from the name when possible. When they can't be parsed, show "Fit unknown".

- [ ] **Step 1:** Write the failing tests, using httpmock and pointing `NetDoor` at the mock:
  - `hf_search_goes_through_door_and_is_logged`.
  - `hf_file_name_cannot_escape_model_dir`: the names `../x.gguf`, `a/b.gguf` and `x.exe` are each refused.
  - `hf_download_pins_revision`.
  - `split_ggufs_are_skipped`.
  - `hf_offline_is_plain_error`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(library): Hugging Face search and pinned downloads`.

### Task 8: Per-page model and the engine router (risky)

**Model:** most capable.

**Files:** Create `src-tauri/src/engine/router.rs`. Modify `lib.rs` (`AppState` engine slot → router), `commands/first_run.rs` (`start_engine` takes a model), `chat/service.rs`, `commands/chat.rs` and `commands/conversations.rs`.

**Interfaces:**
- `EngineRouter::engine_for(conversation) -> Result<Arc<dyn Engine>>` behaves as follows:
  - **Local page, model already loaded:** returns the running engine.
  - **Local page, different model:** stops the supervisor and starts one with that model's file and context. The UI shows "Loading <model>…" through the existing engine note. Only one local model is loaded at a time. A switch waits for streams on other pages, or refuses with plain text if one is writing.
  - **Remote page:** returns the `RemoteEngine`. Until Tasks 10–11 land, a remote `ModelRef` takes the plain "not available" path from Review Focus #4. Task 11 wires in the real engine.
- `set_page_model(conversation_id, ModelRef::Local(model_id) | ModelRef::Remote{engine_id, model})` adds a marker. The engine itself loads lazily on the next send.
- A new page uses `default_model_id`.
- **Review Focus #4:** if the page's model file is gone, or the engine was forgotten, the page loads read-only with "This page's model (<name>) isn't available." and offers "Use <default model> instead", which adds a marker.

- [ ] **Step 1:** Write the failing tests (FakeEngine plus fake launchers):
  - `page_with_missing_model_offers_choice`.
  - `switching_model_restarts_engine_once`.
  - `switch_refused_while_other_page_streams`.
  - `new_page_uses_default_model`.
  - `marker_added_on_model_switch`.
  - `two_pages_same_model_share_engine`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(engine): per-page model with a single-model router`.

### Task 9: Library, presets and model picker UI

**Model:** most capable (design).

**Files:**
- Create `src/features/library/*`, `src/features/presets/*`, `src/features/chat/ModelPicker.tsx` and `SwitchMarker.tsx`.
- Modify `Settings.tsx` (sections Models and Presets), `ChatView.tsx` / `Composer.tsx` (a model and preset picker near the composer), `Message.tsx` / `MessageList.tsx` (render markers) and `mockTauri.ts`.

**Requirements:**
- **Library page:**
  - Catalog cards show name, blurb, size, license and the fit badge with estimated speed.
  - Installed models show size on disk and last used, with delete (confirmed) and "Set as default".
  - The model folder can be changed.
  - "Search Hugging Face" is behind a short note that searching goes online and is logged.
- **Picker:** local models first, then a "Remote" group (Task 11 fills it). The badge appears in each row, and a disabled row reads "Not connected".
- **Presets:** list, edit (advanced fields hidden until "Show advanced"), duplicate, import and export.
- **Markers:** a quiet centred line, e.g. "Switched to Qwen3.5 9B", or "Switched to remote engine: <model>".

- [ ] **Step 1:** Read `craft-floor.md` and `operate.md`.
- [ ] **Step 2:** Write the failing tests:
  - `library shows fit badges with plain labels`
  - `too big models cannot be downloaded without a warning`
  - `picker switches the page model and shows a marker`
  - `advanced preset fields hidden by default`
  - `hf search explains it goes online first`
  - `deleting an installed model asks first`
- [ ] **Step 3:** Run the tests. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run the tests. Expected: PASS.
- [ ] **Step 6:** Take screenshots in both themes (mock mode) and keep them in the task workspace.
- [ ] **Step 7:** Commit `feat(ui): model library, presets and per-page picker`.

### Task 10: NetDoor streaming POST and RemoteEngine (risky)

**Model:** most capable.

**Files:** Modify `src-tauri/src/net/mod.rs`. Create `src-tauri/src/engine/remote.rs` and `engine/remote_code.rs`. Modify `engine/mod.rs` and `engine/llama.rs` (share SSE parsing and request building with `remote.rs`; no duplicated logic).

**Interfaces:**
- `NetDoor::post_json(url, purpose, bearer: &Secret, body) -> Result<Response>` and `NetDoor::post_stream(...)` share these behaviours:
  - The activity guard is held until the stream ends or is dropped.
  - One network_log row per request, with host and purpose only: never the path or query, never the bearer token.
  - Redirects are refused for remote requests. Remote engines must answer directly.
  - The connect timeout is 15 s and the idle timeout is 120 s. As in Task 3, a hang counts only after the first token.
- `Purpose::RemoteEngine` has the label "Remote engine".
- `RemoteEngine::connect(url, secret, door) -> Result<RemoteEngine>` reads `/props` (context size, model name) and `/v1/models`. It implements `Engine`:
  - `count_tokens` uses `/tokenize`;
  - `count_chat_tokens` uses `/apply-template` then `/tokenize`, the same as local;
  - `stream` uses `/v1/chat/completions` with SSE.
- Errors map to plain sentences:
  - unreachable: "Your remote engine isn't reachable. It may have stopped. Start it again, or switch this page to a model on this computer."
  - 401: "Your remote engine didn't accept the key. Paste a new connection code."
  - not llama-server: "That address isn't a Nart-compatible engine."
- `remote_code::parse(code) -> Result<ConnectionCode { url, key }>`. The format is `nart1:` followed by base64url (no padding) of the JSON `{"u":"https://…","k":"<≥32 random chars>"}`. The URL rules from Global Constraints are checked here. `remote_code::format` exists for tests.
- The format is documented in `remote/kaggle/connection-code.md`, and both sides test against the examples there.

- [ ] **Step 1:** Write the failing tests, using an httpmock fake llama-server that serves `/props`, `/v1/models`, `/tokenize`, `/apply-template` and SSE:
  - `remote_stream_goes_through_door_and_logs_host_only`: no token in any log row.
  - `remote_counts_tokens_with_server_tokenizer`.
  - `remote_redirect_refused`.
  - `remote_401_is_plain`.
  - `post_stream_holds_activity_until_end`.
  - `connection_code_rejects_bad_input`: covers bad prefix, bad base64, missing key, short key, `http://` public host, `ftp://`, and over 2 KB.
  - `lan_http_allowed_with_warning_flag`.
  - `check_no_direct_http_still_passes`: run the CI script in the test, or add an assertion.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(engine): remote llama-server engine through the network door`.

### Task 11: Remote engine settings, labels and failure handling (risky: privacy)

**Model:** most capable.

**Files:**
- Create `src-tauri/src/store/remote.rs`, `commands/remote.rs`, `src/features/remote/*`.
- Modify the router (Task 8), `ModelPicker.tsx`, `ChatView.tsx`, `StatusBar.tsx`, `Settings.tsx` (Advanced: "Use a bigger model on another computer") and `mockTauri.ts`.

**Interfaces:**
- `connect_remote(code) -> RemoteView { id, label, model, context, lan_http_warning }`. It parses, connects and saves (one engine at a time, so a new one replaces the old after confirmation).
- `remote_status() -> RemoteView | null`.
- `forget_remote()`.
- `use_local_for_page(conversation_id)`. It adds a marker and switches to the default local model.
- The secret is stored only in `remote_engines.secret` and never returned to the webview.

**Copy (exact):**
- The label near the composer on remote pages: "Replies come from your remote engine, not this computer".
- The settings explanation covers three things in plain words: replies are made on that computer; messages travel there over the internet, and the tunnel provider and the host (for Kaggle, Google) can technically see them; pages stay encrypted on this computer.
- It links to `remote/kaggle/README.md`, shown in-app as three short steps.

- [ ] **Step 1:** Read `craft-floor.md`.
- [ ] **Step 2:** Write the failing tests:
  - Rust:
    - `secret_never_leaves_rust`: no command result contains the key.
    - `remote_drop_marks_interrupted_and_offers_local`.
    - `new_page_never_defaults_to_remote`.
    - `forget_remote_leaves_pages_readable`.
  - TS:
    - `remote page shows the not-this-computer label`
    - `status bar is not "on this computer only" during a remote reply`
    - `pasting a bad code shows the reason and saves nothing`
    - `lan http shows the warning`
    - `unreachable engine offers switch to local, one click, with marker`
- [ ] **Step 3:** Run the tests. Expected: FAIL.
- [ ] **Step 4:** Implement.
- [ ] **Step 5:** Run the tests. Expected: PASS.
- [ ] **Step 6:** Take screenshots in both themes.
- [ ] **Step 7:** Commit `feat(remote): opt-in remote engine with labels and plain failures`.

### Task 12: The Kaggle notebook

**Model:** standard. Write and review only; the owner runs it.

**Files:** Create `remote/kaggle/nart-remote-engine.ipynb`, `remote/kaggle/README.md`, `remote/kaggle/connection-code.md` (format and examples, shared with Task 10's tests) and `remote/kaggle/print_code.py` (a tiny helper the notebook imports, with a pytest test).

**Requirements:**
- Cells:
  1. Check for 2 GPUs and internet; if either is missing, say plainly to turn on "GPU T4 x2" and Internet.
  2. Install a **pinned** llama.cpp CUDA build. The builder's call is building from a pinned tag with `-DGGML_CUDA=ON` for sm_75, or a pinned release binary with sha256. Record the choice in the notebook.
  3. Pick a model from a short curated list (permissive licenses, pinned revisions, sha256) sized for 2×16 GB with a useful context. The builder picks the default and records why.
  4. Generate a key with `secrets.token_urlsafe(32)`.
  5. Start `llama-server --host 127.0.0.1 --api-key <key> -ngl 99 -np 1 --jinja --no-webui` across both GPUs.
  6. Start a no-account tunnel (Cloudflare quick tunnel `cloudflared tunnel --url http://127.0.0.1:<port>`, binary pinned with sha256).
  7. Print the `nart1:` code via `print_code.py`, the session time left, and a warning not to save or share a notebook version containing the code.
- The README covers: three steps for newcomers; what the tunnel and Google can see; that Kaggle's terms apply and accounts can be closed for violations; that sessions last at most 12 hours and quota is 30 GPU hours a week.
- `print_code.py` prints the code once to the live output. It uses `IPython.display` with a "clear on save" note. If the code can't be kept out of saved output, the README says so plainly.

- [ ] **Step 1:** Write the failing test `test_print_code.py::test_matches_spec_examples`: the format output equals the examples in `connection-code.md`. Task 10's `connection_code_rejects_bad_input` and its round-trip test use the same examples.
- [ ] **Step 2:** Run `python -m pytest remote/kaggle` locally. Expected: FAIL.
- [ ] **Step 3:** Write the notebook, README and helper.
- [ ] **Step 4:** Run the test. Expected: PASS. Then run `jupyter nbconvert --to script` (or an nbformat lint) to prove the notebook parses.
- [ ] **Step 5:** Commit `feat(remote): Kaggle T4 x2 notebook and connection code spec`. Mark it **unverified until the owner runs it once** in the ledger and the README.

### Task 13: Passphrase mode (risky: keys)

**Model:** most capable.

**Files:**
- Create `src-tauri/src/store/passphrase.rs`, `commands/passphrase.rs`, `src/features/unlock/UnlockScreen.tsx`, `src/features/settings/PassphraseControls.tsx`.
- Modify `store/key.rs` (zeroize key bytes on drop, the Plan 1 parked item), `store/mod.rs`, `lib.rs` (a locked startup state), `commands/first_run.rs` (`app_status` gains `"locked"`) and `App.tsx`.

**Interfaces:**
- **Mode marker:** a small non-secret file `<data>/key-mode` containing `credential` or `passphrase`, plus the Argon2id salt and parameters. It never contains a key.
- **`locked` status:** with mode passphrase, the app starts in `locked`. Nothing opens until `unlock(passphrase)`: no store, no network-log writes, no engine, no update check. Each wrong passphrase adds a delay of 0.5 s × attempts, capped at 5 s. The message is "That passphrase didn't open your notebook. Try again."
- **`set_passphrase(new)`:**
  1. Derive the key with Argon2id (parameters tuned for about 1 s on the dev PC, recorded as a ruling).
  2. Run `PRAGMA rekey` while the old key is still in Credential Manager.
  3. Write the marker atomically (temp file, then rename).
  4. Only after both succeed, delete the Credential Manager entry.
- **`remove_passphrase(current)`** is the reverse: rekey to a new random key, store it in Credential Manager, write the marker, done.
- **Launch with a half-finished switch:** if the marker and the key disagree, try both possible keys before showing any error, and log what happened.
- **Copy:** "If you forget it, your pages can't be recovered. Not by you, and not by anyone else." This shows before setting, and setting needs the passphrase typed twice. Settings explains what each mode protects against (spec §6.6).

- [ ] **Step 1:** Write the failing tests:
  - `rekey_crash_at_each_step_recovers`: inject a failure after rekey, after the marker write and after the credential delete, and check that each relaunch opens with the existing data.
  - `locked_start_opens_nothing`: no network_log row and no engine start before unlock.
  - `wrong_passphrase_backs_off`.
  - `remove_passphrase_restores_credential_mode`.
  - `key_bytes_zeroized_on_drop`.
  - TS: `unlock screen explains, retries, and never shows raw errors`, and `setting a passphrase warns it cannot be recovered and needs it twice`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(store): optional passphrase mode with crash-safe rekey`.

### Task 14 (optional): The faster NVIDIA engine

**Model:** standard. Do it only if the owner wants to continue at this point; otherwise move it to Plan 4 with a ledger note.

**Files:** Modify `scripts/fetch-engine.ps1` / `src-tauri/engine.lock` (record the pinned CUDA 12 Windows build of the same llama.cpp tag, with sha256), `net/mod.rs` (`Purpose::EngineDownload`), `engine/sidecar.rs` (choose the CUDA binary when it's installed and an NVIDIA GPU is present, otherwise Vulkan), `commands/settings.rs` and `Settings.tsx`.

**Interfaces:**
- `download_cuda_engine()` downloads through the door into `<data>/engines/cuda/`. It verifies the checksum and is resumable. The UI explains it's about N MB and only helps NVIDIA cards.
- The sidecar falls back to Vulkan with a plain note if the CUDA engine fails to start.

- [ ] **Step 1:** Write the failing tests: `cuda_engine_chosen_only_with_nvidia_and_installed`, `cuda_failure_falls_back_to_vulkan`, `engine_download_is_logged_and_verified`.
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests. Expected: PASS.
- [ ] **Step 5:** Commit `feat(engine): optional CUDA engine for NVIDIA cards`.

---

## Spec coverage for Plan 2

| Design / spec item | Task |
|---|---|
| Name Nart | 1 |
| Plan 1 carry-overs: release log, raw causes, activity snapshot | 2 |
| Plan 1 carry-over: slow CPU idle restart | 3 |
| Data model for library, presets, remote, markers | 4 |
| §6.8 presets | 5, 9 |
| §6.4 catalog, fit badges, installed models, model folder | 6, 9 |
| §6.4 Hugging Face search | 7, 9 |
| §6.2 per-page model and preset, switch marked in transcript | 4, 5, 8, 9 |
| Design §4 remote engine (door, labels, failures, code) | 10, 11 |
| Design §4.4 Kaggle notebook | 12 |
| §6.6 passphrase mode, zeroize | 13 |
| §8.3 optional CUDA build | 14 (optional) |

## Owner steps (cannot be done on the dev PC)

- Run the Kaggle notebook once, paste the code into Nart (built in CI, or on a PC where the engine can run), and chat once. Mismatches found here are expected fixes.
- Rename the GitHub repo to `nart`, if wanted. GitHub redirects the old URL.
