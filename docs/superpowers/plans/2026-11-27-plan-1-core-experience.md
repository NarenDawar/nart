# Plan 1: Core Experience Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows build where a newcomer installs the app, goes through first run (hardware check, recommended model download), and chats with a local model. Chats are encrypted on disk, branching works, the ink margin shows how full memory is, old turns get condensed instead of cut, and every outbound request shows up in a network log.

**Architecture:** Tauri 2 app. A Rust core (`src-tauri/src/`) owns storage, the network door, hardware detection, the llama.cpp sidecar and chat logic, behind thin typed Tauri commands. A React + TypeScript webview renders the interface and talks to Rust only through generated bindings and events. The webview's CSP blocks every external connection.

**Tech Stack:** Rust 1.93, Tauri 2.12, tauri-plugin-shell (sidecar), tauri-specta 2 + specta (typed IPC), rusqlite with `bundled-sqlcipher-vendored-openssl` + rusqlite_migration, keyring 3, reqwest (rustls, stream), tokio + tokio-util, thiserror, sha2, sysinfo, `windows` crate (DXGI), pdf-extract; React 19, TypeScript 5 strict, Vite, pnpm 10, Vitest + Testing Library, react-markdown + remark-gfm + shiki, Radix primitives (behavior only), WebdriverIO + tauri-driver. Node 22.

**Spec:** `docs/superpowers/specs/2026-11-27-local-chat-app-design.md`

**Later plans (not this one):** Plan 2: model library + Hugging Face search + presets + passphrase mode. Plan 3: compare + leaderboard. Plan 4: updater, signing, brand/logo, landing page, README, docs, volunteer beta.

## Global Constraints

- Internal identity never changes: bundle identifier `dev.localchat.app`, data folder name `localchat`, credential-store service `dev.localchat.app` / account `db-key`, Rust package `localchat`. Display name "Moss" lives in one constant per side (`src-tauri/src/brand.rs`, `src/brand.ts`) and nowhere else.
- No outbound network call except through `net::NetDoor` (Task 4). CSP: `default-src 'self'; connect-src ipc: http://ipc.localhost; img-src 'self' asset: data:; style-src 'self' 'unsafe-inline'; font-src 'self'`. No remote fonts, CDNs, telemetry or crash reporting.
- llama-server binds `127.0.0.1` only, on a random free port, with a per-session random `--api-key`.
- In-app copy: plain language, no em dashes, notebook vocabulary ("New page", "On this computer only", "memory used"). User-facing errors name the problem and the recovery.
- Every UI task loads `~/.claude/skills/impeccable/reference/craft-floor.md` first and follows it (guidance only, never run the `impeccable` CLI). No gradients-as-decoration, gradient text, sparkle icons, emoji/glyph icons, glass blur, glow halos, eyebrow labels, or untouched browser defaults (selection, scrollbar, focus ring, caret).
- Colors only from tokens in `src/design/tokens.css` (spec §7.2 table). Fonts self-hosted: Hanken Grotesk (UI), Literata (assistant replies).
- Motion 150–250 ms, state changes only; honor `prefers-reduced-motion`.
- Rust: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` clean. TS: `tsc --noEmit`, ESLint and Prettier clean.
- Never truncate context silently (spec §6.3).
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **The engine dies mid-reply** (crash, antivirus kill, out of memory): the partial reply is kept and marked "interrupted", the supervisor restarts the engine, and the user sees a plain message with "Try again". Pinned in Task 6 (`supervisor_restarts_after_kill`) and Task 9 (`stream_error_marks_message_interrupted`).
2. **The app closes during a reply or a condense:** on next launch the database is consistent. Any message left `streaming` becomes `interrupted`, and a half-finished condensation is never applied. Pinned in Task 3 (`startup_marks_streaming_as_interrupted`) and Task 8 (`condense_is_atomic`).
3. **The credential-store key is missing but the database exists** (Windows profile reset, copied data folder): the app shows a recovery screen and never silently creates a new database over the old one. Pinned in Task 3 (`missing_key_with_existing_db_is_an_error`) and Task 12 (`KeyMissingScreen` test).
4. **A download is interrupted, the disk fills, or the checksum doesn't match:** it resumes when possible, the error is plain, and no corrupt model is ever registered as installed. Pinned in Task 4 (`download_resumes_from_partial`, `checksum_mismatch_deletes_file`) and Task 12.
5. **One message or attachment is bigger than the whole context:** refused before sending, with the size and what fits. Never sent and silently cut. Pinned in Task 8 (`oversized_input_is_rejected`) and Task 11 (`attachment_too_big_is_blocked`).

---

## File Structure

```
src-tauri/
  Cargo.toml, tauri.conf.json, build.rs, capabilities/default.json
  binaries/                     # llama-server sidecar (fetched, git-ignored)
  engine.lock                   # pinned llama.cpp build + sha256
  src/
    main.rs, lib.rs             # app setup, state wiring, command registration
    brand.rs                    # display name constant
    error.rs                    # AppError (serializable to UI)
    commands/                   # thin Tauri commands, one file per area
      mod.rs, chat.rs, conversations.rs, first_run.rs, settings.rs, privacy.rs
    store/
      mod.rs                    # Store: open, migrations, pragmas
      key.rs                    # KeyManager (credential store)
      migrations/001_init.sql
      conversations.rs          # conversation + message + condensation repos
      network_log.rs, settings.rs, models.rs
    net/
      mod.rs                    # NetDoor + Purpose
      download.rs               # resumable, checksummed downloads
    hardware/
      mod.rs                    # HardwareInfo, detect(), summary(), recommend()
      gpu_windows.rs
      calibrate.rs
    engine/
      mod.rs                    # Engine trait, ChatRequest, StreamEvent
      sidecar.rs                # Supervisor: spawn, health, restart
      llama.rs                  # LlamaEngine: HTTP client to llama-server
      context.rs                # choose_context_size()
    chat/
      mod.rs
      tree.rs                   # branch paths, siblings
      prompt.rs                 # assemble prompt from a path
      memory.rs                 # usage, warn/condense thresholds, condense()
      titles.rs
      attachments.rs
    catalog.rs                  # loads catalog/models.json
catalog/models.json             # curated catalog (Plan 1: default + small fallback)
scripts/fetch-engine.ps1
src/
  main.tsx, brand.ts
  ipc/bindings.ts               # generated by tauri-specta (committed)
  design/tokens.css, base.css, fonts/  # self-hosted woff2
  app/AppShell.tsx, Sidebar.tsx, StatusBar.tsx, theme.ts
  features/chat/ ChatView.tsx, MessageList.tsx, Message.tsx, Composer.tsx,
                 InkMargin.tsx, BranchSwitcher.tsx, CondensedMark.tsx, useChatStream.ts
  features/conversations/ ConversationList.tsx, groupByDate.ts
  features/first-run/ FirstRun.tsx, steps/*.tsx, KeyMissingScreen.tsx
  features/settings/ Settings.tsx, NetworkLog.tsx, DataControls.tsx
  icons/                        # restyled Lucide subset, one stroke weight
e2e/ wdio.conf.ts, first-run.e2e.ts, chat.e2e.ts
.github/workflows/ci.yml
docs/ARCHITECTURE.md
```

---

### Task 1: Scaffold, tooling and CI

**Files:**
- Create: everything under `src-tauri/` scaffold, `package.json`, `vite.config.ts`, `tsconfig.json`, `eslint.config.js`, `.prettierrc`, `vitest.config.ts`, `src/main.tsx`, `src/brand.ts`, `src-tauri/src/brand.rs`, `.github/workflows/ci.yml`, `docs/ARCHITECTURE.md`
- Modify: `.gitignore` (add `node_modules/`, `dist/`, `src-tauri/target/`, `src-tauri/binaries/`, `*.gguf`)
- Test: `src/brand.test.ts`, `src-tauri/src/brand.rs` (unit test)

**Interfaces:**
- Produces: `APP_NAME: &str = "Moss"` (Rust) and `export const APP_NAME = "Moss"` (TS); the `pnpm test`, `pnpm lint`, `pnpm typecheck`, `cargo test` commands every later task runs; a working `pnpm tauri dev`.

- [ ] **Step 1:** Scaffold with `pnpm create tauri-app` (React + TypeScript, pnpm) into the repo root, then set `identifier` to `dev.localchat.app`, `productName` to `Moss`, and the CSP from Global Constraints in `tauri.conf.json`. Pin `tauri = "2.12"` and `@tauri-apps/api` / `@tauri-apps/cli` to matching 2.12.x.
- [ ] **Step 2:** Write the failing tests:

```ts
// src/brand.test.ts
import { APP_NAME } from "./brand";
test("display name lives in one constant", () => expect(APP_NAME).toBe("Moss"));
```
```rust
// src-tauri/src/brand.rs
#[cfg(test)] mod tests { #[test] fn name() { assert_eq!(super::APP_NAME, "Moss"); } }
```

- [ ] **Step 3:** Run `pnpm vitest run src/brand.test.ts` and `cargo test --manifest-path src-tauri/Cargo.toml brand`. Expected: FAIL (module missing).
- [ ] **Step 4:** Add the two constants. Configure TS `strict: true`, `noUncheckedIndexedAccess: true`; ESLint (typescript-eslint strict + react-hooks); Prettier; Vitest with jsdom + Testing Library. Add scripts: `test`, `lint`, `typecheck`, `format:check`.
- [ ] **Step 5:** Run both tests again. Expected: PASS. Then `pnpm tauri dev` opens a window.
- [ ] **Step 6:** Write `.github/workflows/ci.yml`: on push/PR, `windows-latest`, set up pnpm 10 + Node 22 + Rust stable, cache, run `pnpm install --frozen-lockfile`, `pnpm typecheck`, `pnpm lint`, `pnpm format:check`, `pnpm test`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- [ ] **Step 7:** Write `docs/ARCHITECTURE.md`: the three processes, the module map from File Structure, the "one door to the network" rule, and the stable-identity rule. Keep it under 120 lines.
- [ ] **Step 8:** Commit: `chore: scaffold Tauri app with tooling and CI`.

---

### Task 2: Design tokens, fonts and the app shell

**Files:**
- Create: `src/design/tokens.css`, `src/design/base.css`, `src/design/fonts/*.woff2` (+ OFL license files), `src/app/AppShell.tsx`, `src/app/Sidebar.tsx`, `src/app/StatusBar.tsx`, `src/app/theme.ts`, `src/icons/index.tsx`
- Test: `src/app/theme.test.ts`, `src/app/AppShell.test.tsx`

**Interfaces:**
- Produces: `type ThemePref = "light" | "dark" | "system"`; `applyTheme(pref: ThemePref, systemDark: boolean): "light" | "dark"` (sets `data-theme` on `<html>`); `<AppShell sidebar main />` layout; `<StatusBar state="idle" | "network" />` showing "On this computer only" when idle; icon components `Icon.Plus`, `Icon.Lock`, `Icon.Paperclip`, `Icon.ArrowUp`, `Icon.Sliders`, `Icon.Chevron`, `Icon.Stop`, `Icon.Copy`, `Icon.Refresh`, `Icon.Pencil`.

- [ ] **Step 1:** Read `craft-floor.md` and `operate.md` from the impeccable skill. Open `.superpowers/brainstorm/*/content/moss-v3.html` as the visual reference.
- [ ] **Step 2:** Write the failing tests:

```ts
test("system pref follows OS", () => {
  expect(applyTheme("system", true)).toBe("dark");
  expect(document.documentElement.dataset.theme).toBe("dark");
});
test("explicit pref wins over OS", () => expect(applyTheme("light", true)).toBe("light"));
test("status bar says on this computer only when idle", () => {
  render(<StatusBar state="idle" />);
  expect(screen.getByText("On this computer only")).toBeInTheDocument();
});
```

- [ ] **Step 3:** Run `pnpm vitest run src/app`. Expected: FAIL.
- [ ] **Step 4:** Implement. `tokens.css` defines every token from spec §7.2 for `[data-theme=light]` and `[data-theme=dark]`, plus a type scale (ratio 1.125–1.2, fixed rem), spacing, radii (controls 8px, bubbles 14px, panels 12px), and state colors (danger, warning) tinted to the palette. `base.css` themes `::selection`, `caret-color`, scrollbars, `:focus-visible` rings from the accent, and `prefers-reduced-motion`. Icons: copy the needed Lucide SVG paths (ISC license, credit in `src/icons/LICENSE`) into components with `stroke-width: 1.6`, `currentColor`.
- [ ] **Step 5:** Run tests. Expected: PASS. Run `pnpm tauri dev`, check the shell at 900×600 and 1440×900 in both themes against the craft-floor checks (contrast ≥4.5:1, focus visible, no default scrollbars). Fix before moving on.
- [ ] **Step 6:** Commit: `feat(ui): design tokens, self-hosted fonts and app shell`.

---

### Task 3: Encrypted store, key manager and migrations

**Files:**
- Create: `src-tauri/src/store/{mod.rs,key.rs,conversations.rs,network_log.rs,settings.rs,models.rs}`, `src-tauri/src/store/migrations/001_init.sql`, `src-tauri/src/error.rs`
- Test: `#[cfg(test)]` modules in each file, using `tempfile`

**Interfaces:**
- Produces:
  - `pub struct DbKey([u8; 32])`; `pub trait KeySource { fn load(&self) -> Result<Option<DbKey>>; fn store(&self, k: &DbKey) -> Result<()>; fn delete(&self) -> Result<()>; }`; `KeyringSource` (service `dev.localchat.app`, account `db-key`) and `MemoryKeySource` (tests).
  - `pub enum OpenOutcome { Opened(Store), KeyMissing }`; `Store::open_or_create(dir: &Path, keys: &dyn KeySource) -> Result<OpenOutcome>`; `Store::wipe(dir: &Path, keys: &dyn KeySource) -> Result<()>`.
  - `Store::conn(&self) -> MutexGuard<Connection>`; repo functions in `conversations.rs`: `create_conversation(&Store, title: &str, model_id: Option<i64>) -> Result<ConversationId>`, `insert_message(&Store, NewMessage) -> Result<MessageId>`, `update_message_content(&Store, MessageId, &str, MessageStatus) -> Result<()>`, `get_message`, `children(&Store, MessageId) -> Result<Vec<Message>>`, `set_active_leaf(&Store, ConversationId, MessageId)`, `list_conversations(&Store, search: Option<&str>) -> Result<Vec<ConversationSummary>>`, `rename_conversation`, `delete_conversation`, `insert_condensation(&Store, NewCondensation) -> Result<i64>`, `condensations_for(&Store, ConversationId) -> Result<Vec<Condensation>>`.
  - `network_log.rs`: `append(&Store, NetLogEntry) -> Result<()>`, `list(&Store, limit: u32) -> Result<Vec<NetLogEntry>>`.
  - `settings.rs`: `get<T: DeserializeOwned>(&Store, key: &str) -> Result<Option<T>>`, `set<T: Serialize>(&Store, key: &str, v: &T) -> Result<()>`.
  - `models.rs`: `register_installed(&Store, InstalledModel) -> Result<i64>`, `list_installed`, `remove_installed`.
  - Types: `ConversationId(i64)`, `MessageId(i64)`, `enum Role { System, User, Assistant }`, `enum MessageStatus { Complete, Streaming, Stopped, Interrupted, Error }`, `struct Message { id, conversation_id, parent_id: Option<MessageId>, role, content, status, model_id: Option<i64>, token_count: Option<u32>, created_at: i64 }`, `struct Condensation { id, conversation_id, first_message_id, last_message_id, summary, token_count: u32, created_at }`.
  - `AppError` enum (`thiserror`, `serde::Serialize` as `{ kind, message }`) used by every command.

Schema (`001_init.sql`): tables `conversations(id, title, created_at, updated_at, model_id, preset_id, active_leaf_id, pinned)`, `messages(id, conversation_id, parent_id, role, content, status, model_id, token_count, created_at)` with index on `(conversation_id, parent_id)`, `attachments(id, message_id, filename, extracted_text, byte_size)`, `condensations(...)` as above, `models(id, source, repo, file, quant, size_bytes, license, path, sha256, installed_at, last_used)`, `presets(id, name, system_prompt, params_json, builtin)`, `network_log(id, at, host, purpose, method, bytes_in, bytes_out, status)`, `settings(key PRIMARY KEY, value_json)`, and an FTS5 table `messages_fts(content)` kept in sync by triggers.

- [ ] **Step 1:** Write the failing tests:

```rust
#[test] fn creates_db_and_key_on_first_run() {
    let d = tempdir().unwrap(); let k = MemoryKeySource::default();
    assert!(matches!(Store::open_or_create(d.path(), &k).unwrap(), OpenOutcome::Opened(_)));
    assert!(k.load().unwrap().is_some());
}
#[test] fn file_is_not_plaintext_sqlite() {
    /* after open + insert, first 16 bytes of the db file != b"SQLite format 3\0" */
}
#[test] fn missing_key_with_existing_db_is_an_error() {
    /* create, then k.delete(); open_or_create returns OpenOutcome::KeyMissing and the db file is untouched (same size + mtime) */
}
#[test] fn wrong_key_fails_to_open() { /* swap in a different key → Err, not a new empty db */ }
#[test] fn secure_delete_is_on() { /* PRAGMA secure_delete returns 1 */ }
#[test] fn startup_marks_streaming_as_interrupted() {
    /* insert a message with status Streaming, reopen the store → status Interrupted */
}
#[test] fn search_finds_message_text() { /* list_conversations(Some("sourdough")) returns the conversation with that word in a message */ }
#[test] fn delete_conversation_removes_messages_and_fts_rows() {}
#[test] fn wipe_removes_db_and_key() {}
```

- [ ] **Step 2:** Run `cargo test store::`. Expected: FAIL.
- [ ] **Step 3:** Implement. On open: `PRAGMA key` with the hex key as the first statement, then `PRAGMA cipher_memory_security = ON`, `secure_delete = ON`, `foreign_keys = ON`, `journal_mode = WAL`; run `rusqlite_migration`; then `UPDATE messages SET status='interrupted' WHERE status='streaming'`. A new key comes from `getrandom` only when no database file exists. The connection is a `Mutex<Connection>` (single writer is fine at this scale).
- [ ] **Step 4:** Run `cargo test store::`. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(store): SQLCipher store, credential-store key, migrations`.

---

### Task 4: The network door and resumable downloads

**Files:**
- Create: `src-tauri/src/net/mod.rs`, `src-tauri/src/net/download.rs`
- Test: in-file tests using `httpmock`

**Interfaces:**
- Consumes: `store::network_log::append`, `NetLogEntry`.
- Produces:
  - `pub enum Purpose { ModelDownload, HuggingFaceSearch, UpdateCheck }` (the only reasons the app may go online).
  - `pub struct NetDoor { client: reqwest::Client, store: Arc<Store>, events: broadcast::Sender<NetActivity> }`; `NetDoor::get(&self, url: &Url, purpose: Purpose) -> Result<reqwest::Response>`; `NetDoor::activity(&self) -> broadcast::Receiver<NetActivity>` where `enum NetActivity { Started { host, purpose }, Finished { host } }`.
  - `download::download_file(door: &NetDoor, url: &Url, dest: &Path, expected_sha256: &str, progress: impl Fn(DownloadProgress), cancel: CancellationToken) -> Result<PathBuf>`; `struct DownloadProgress { downloaded: u64, total: Option<u64>, bytes_per_sec: f64 }`. Writes to `dest.with_extension("part")`, resumes with `Range` when the `.part` exists, renames only after the checksum matches.

- [ ] **Step 1:** Write the failing tests:

```rust
#[tokio::test] async fn every_request_is_logged() { /* get() against mock → network_log has 1 row with host + purpose */ }
#[tokio::test] async fn activity_events_bracket_the_request() { /* Started then Finished received */ }
#[tokio::test] async fn download_resumes_from_partial() {
    /* write first 1000 bytes to .part; mock asserts Range: bytes=1000- and returns 206; final file sha matches */
}
#[tokio::test] async fn checksum_mismatch_deletes_file() { /* Err(AppError::ChecksumMismatch), neither .part nor final exists */ }
#[tokio::test] async fn cancel_keeps_partial_for_resume() {}
#[tokio::test] async fn disk_full_is_a_plain_error() { /* simulate write error → AppError::DiskFull with a message naming free space needed */ }
```

- [ ] **Step 2:** Run `cargo test net::`. Expected: FAIL.
- [ ] **Step 3:** Implement. reqwest built with `rustls-tls`, no default features beyond `stream`, user agent `"Moss/<version>"` (no user data). Hash while streaming (sha2). Map `std::io::ErrorKind::StorageFull` to `AppError::DiskFull`. Add a CI check script `scripts/check-no-direct-http.ps1` that fails if `reqwest::` appears outside `src-tauri/src/net/`, and call it from `ci.yml`.
- [ ] **Step 4:** Run `cargo test net::`. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(net): single logged network door and resumable downloads`.

---

### Task 5: Hardware detection, recommendation and calibration

**Files:**
- Create: `src-tauri/src/hardware/{mod.rs,gpu_windows.rs,calibrate.rs}`, `src-tauri/src/catalog.rs`, `catalog/models.json`
- Test: in-file tests with fixture `HardwareInfo` values

**Interfaces:**
- Produces:
  - `struct GpuInfo { name: String, vendor: GpuVendor, dedicated_vram_bytes: u64, shared_bytes: u64, integrated: bool }`; `enum GpuVendor { Nvidia, Amd, Intel, Apple, Other }`.
  - `struct HardwareInfo { gpus: Vec<GpuInfo>, total_ram_bytes: u64, available_ram_bytes: u64, free_disk_bytes: u64, cpu_name: String, cpu_threads: u32 }`; `hardware::detect(models_dir: &Path) -> HardwareInfo`.
  - `hardware::summary(&HardwareInfo) -> String` (one plain sentence).
  - `catalog::load() -> Catalog` (embedded with `include_str!`); `struct CatalogModel { id: String, name: String, blurb: String, repo: String, file: String, url: Url, sha256: String, size_bytes: u64, license: String, params_b: f32, max_context: u32 }`.
  - `hardware::recommend(&HardwareInfo, &Catalog) -> Recommendation { model_id: String, reason: String }`.
  - `calibrate::run(engine: &dyn Engine) -> Result<Calibration { tokens_per_sec: f32 }>` (stored in settings key `calibration`).

- [ ] **Step 1:** Fill `catalog/models.json` with two entries: the default (Qwen3.5-4B Instruct, Q4_K_M GGUF) and a small fallback (the best-licensed ~1–2B instruct model at Q4_K_M). For each, open the official Hugging Face model card, confirm the license is Apache-2.0 or MIT, and record the exact file URL, size and sha256 shown by Hugging Face. If Qwen3.5-4B's license isn't permissive, use the next best permissive 3–4B model and note it in the commit message.
- [ ] **Step 2:** Write the failing tests:

```rust
#[test] fn summary_for_integrated_amd_laptop() {
    let hw = fixture_7730u(); // AMD iGPU, 512 MB dedicated, 16 GB RAM
    assert_eq!(summary(&hw), "Your PC has AMD Radeon Graphics built into the processor and 16 GB of memory, which is good for small models.");
}
#[test] fn summary_for_discrete_nvidia() { /* "...an NVIDIA GeForce RTX 3060 with 12 GB of graphics memory, which is good for small and medium models." */ }
#[test] fn recommends_default_with_8gb_available() { /* available_ram 9 GB, no dGPU → default id */ }
#[test] fn recommends_fallback_on_low_memory() { /* available_ram 5 GB → fallback id, reason mentions memory */ }
#[test] fn recommends_fallback_when_disk_too_small() { /* free_disk < default size + 1 GB → fallback, reason mentions space */ }
#[test] fn catalog_entries_are_complete() { /* every entry: sha256 is 64 hex chars, license in ["Apache-2.0","MIT"], url host is huggingface.co */ }
```

Thresholds (builder's calls, spec §12): default model when `available_ram + dedicated_vram ≥ 8 GiB` and free disk ≥ model size + 1 GiB; otherwise fallback. Size words: < 10 GiB effective → "small models", 10–24 → "small and medium models", > 24 → "medium and large models".

- [ ] **Step 3:** Run `cargo test hardware:: catalog::`. Expected: FAIL.
- [ ] **Step 4:** Implement. RAM, CPU and disk from `sysinfo`. GPUs on Windows from DXGI (`IDXGIFactory1::EnumAdapters1`, `DXGI_ADAPTER_DESC1`), skipping the software adapter; integrated = dedicated VRAM < 1 GiB and shared > 0. Non-Windows `detect()` returns an empty GPU list for now (macOS is v1.1).
- [ ] **Step 5:** Run tests. Expected: PASS. Run detection on the dev PC and paste the real summary into the commit message.
- [ ] **Step 6:** Commit: `feat(hardware): detection, plain-language summary, model recommendation`.

---

### Task 6: llama.cpp sidecar and the Engine

**Files:**
- Create: `scripts/fetch-engine.ps1`, `src-tauri/engine.lock`, `src-tauri/src/engine/{mod.rs,sidecar.rs,llama.rs,context.rs}`
- Modify: `src-tauri/tauri.conf.json` (`bundle.externalBin: ["binaries/llama-server"]`), `src-tauri/capabilities/default.json` (shell sidecar permission scoped to `llama-server`)
- Test: unit tests in-file; integration test `src-tauri/tests/engine_live.rs` gated on env `MOSS_TEST_MODEL`

**Interfaces:**
- Consumes: `hardware::HardwareInfo`.
- Produces:
  - `pub struct ChatMessage { role: Role, content: String }`; `pub struct ChatRequest { messages: Vec<ChatMessage>, max_tokens: u32, temperature: f32, top_p: f32 }`.
  - `pub enum StreamEvent { Token(String), Done { completion_tokens: u32 }, Error(String) }`.
  - `#[async_trait] pub trait Engine: Send + Sync { fn context_size(&self) -> u32; async fn count_tokens(&self, text: &str) -> Result<u32>; async fn count_chat_tokens(&self, msgs: &[ChatMessage]) -> Result<u32>; async fn stream(&self, req: ChatRequest, tx: mpsc::Sender<StreamEvent>, cancel: CancellationToken) -> Result<()>; }`.
  - `FakeEngine` (test helper, `#[cfg(any(test, feature = "test-util"))]`): counts tokens as whitespace-separated words, streams scripted tokens.
  - `context::choose_context_size(model_max: u32, model_file_bytes: u64, hw: &HardwareInfo) -> u32`.
  - `sidecar::Supervisor::start(app: &AppHandle, model_path: &Path, ctx: u32, gpu_layers: i32) -> Result<Supervisor>`; `Supervisor::engine(&self) -> Arc<LlamaEngine>`; `Supervisor::stop(&self)`; auto-restart on unexpected exit (max 3 tries in 60 s, then `AppError::EngineUnavailable`).

- [ ] **Step 1:** Write `scripts/fetch-engine.ps1`: reads `engine.lock` (`build = "bNNNNN"`, `asset = "llama-bNNNNN-bin-win-vulkan-x64.zip"`, `sha256 = "..."`), downloads from the official `ggml-org/llama.cpp` GitHub release, verifies sha256, extracts `llama-server.exe` and its DLLs into `src-tauri/binaries/`, renaming the exe to `llama-server-x86_64-pc-windows-msvc.exe` (Tauri's sidecar naming). Pick the newest release at least two weeks old, record it in `engine.lock`, and run the script. Call it from `ci.yml` before the Rust steps.
- [ ] **Step 2:** Write the failing unit tests:

```rust
#[test] fn context_capped_by_model_max() { assert!(choose_context_size(8192, GIB_2_5, &big_hw()) <= 8192); }
// laptop_busy(): 5 GiB available RAM + 0.5 GiB VRAM → budget 1.5 GiB → 1 full GiB → 8192
#[test] fn context_shrinks_on_low_memory() { assert_eq!(choose_context_size(262_144, GIB_2_5, &laptop_busy()), 8192); }
// big_hw(): 24 GiB available → clamps to 32768
#[test] fn context_capped_at_32k() { assert_eq!(choose_context_size(262_144, GIB_2_5, &big_hw()), 32768); }
// tiny_hw(): 3 GiB available → negative budget → floor
#[test] fn context_never_below_floor() { assert_eq!(choose_context_size(262_144, GIB_2_5, &tiny_hw()), 2048); }
#[test] fn server_args_bind_localhost_with_key() {
    let a = sidecar::server_args(Path::new("m.gguf"), 8192, 99, 51234, "k");
    assert!(a.windows(2).any(|w| w == ["--host", "127.0.0.1"]));
    assert!(a.windows(2).any(|w| w == ["--api-key", "k"]));
    assert!(a.contains(&"--jinja".to_string()));
}
```

Context sizing (builder's call): memory budget = `available_ram + dedicated_vram − model_file_bytes − 1.5 GiB headroom`; allow 8192 tokens per full GiB of budget; clamp to `[2048, min(model_max, 32768)]`, rounded down to a multiple of 1024.

- [ ] **Step 3:** Run `cargo test engine::`. Expected: FAIL.
- [ ] **Step 4:** Implement. `server_args(model, ctx, gpu_layers, port, key)` → `-m`, `-c`, `-ngl`, `--host 127.0.0.1`, `--port`, `--api-key`, `--jinja`, `--no-webui`. The port comes from binding `127.0.0.1:0` and releasing it. The key comes from 32 random bytes as hex. Health: poll `GET /health` until 200 (timeout 120 s, so a big model can load). `count_tokens` → `POST /tokenize {content}` → `tokens.len()`. `count_chat_tokens` → `POST /apply-template {messages}` then tokenize the returned prompt. `stream` → `POST /v1/chat/completions` with `stream: true`; parse SSE `data:` lines; on cancel, drop the request. The engine HTTP client is a separate localhost-only `reqwest::Client` inside `engine/llama.rs`; it's allowed by the CI check because it can only reach `127.0.0.1` (assert that in `LlamaEngine::new`). Add that path to the allow-list in `check-no-direct-http.ps1`. Default `gpu_layers = 99` (llama.cpp falls back to CPU for whatever doesn't fit).
- [ ] **Step 5:** Write the live integration tests (skipped unless `MOSS_TEST_MODEL` points at a GGUF):

```rust
#[tokio::test] async fn streams_a_reply() { /* stream "Say hi" → ≥1 Token then Done */ }
#[tokio::test] async fn count_tokens_matches_server() { /* count_tokens("hello world") > 0 */ }
#[tokio::test] async fn supervisor_restarts_after_kill() {
    /* kill the child process; within 30 s engine().count_tokens works again */
}
#[tokio::test] async fn rejects_requests_without_key() { /* raw GET /v1/models without auth → 401 */ }
```

In CI, download SmolLM2-135M-Instruct Q8_0 GGUF (Apache-2.0, ~145 MB, cached by sha256) and set `MOSS_TEST_MODEL`.
- [ ] **Step 6:** Run `cargo test engine::` and `MOSS_TEST_MODEL=<path> cargo test --test engine_live`. Expected: PASS.
- [ ] **Step 7:** Commit: `feat(engine): llama.cpp sidecar supervisor and Engine trait`.

---

### Task 7: Conversation tree and prompt assembly

**Files:**
- Create: `src-tauri/src/chat/{mod.rs,tree.rs,prompt.rs}`
- Test: in-file tests using a temp `Store`

**Interfaces:**
- Consumes: store conversation repo (Task 3), `ChatMessage` (Task 6).
- Produces:
  - `tree::path_to(&Store, leaf: MessageId) -> Result<Vec<Message>>` (root → leaf).
  - `tree::siblings(&Store, id: MessageId) -> Result<SiblingInfo { index: usize, count: usize, ids: Vec<MessageId> }>` ("2 of 3").
  - `tree::latest_leaf_under(&Store, id: MessageId) -> Result<MessageId>` (follows the most recent child at each step).
  - `prompt::assemble(path: &[Message], condensations: &[Condensation], system_prompt: &str) -> Vec<ChatMessage>`.

- [ ] **Step 1:** Write the failing tests:

```rust
#[test] fn path_runs_root_to_leaf() { /* u1 → a1 → u2 → a2; path_to(a2) ids == [u1,a1,u2,a2] */ }
#[test] fn edit_creates_sibling_branch() { /* u2' with parent a1; siblings(u2') == {index:1,count:2} */ }
#[test] fn latest_leaf_follows_newest_children() {}
#[test] fn assemble_puts_system_prompt_first() {}
#[test] fn assemble_replaces_condensed_range_with_summary() {
    /* path [u1,a1,u2,a2,u3]; condensation covers u1..a1 → [system, system("Summary of the earlier conversation:\n<summary>"), u2, a2, u3] */
}
#[test] fn assemble_uses_latest_condensation_on_the_path() {}
#[test] fn assemble_ignores_condensation_from_another_branch() {
    /* condensation ends at a message not on this path → not applied */
}
#[test] fn assemble_skips_error_and_empty_messages() {}
```

- [ ] **Step 2:** Run `cargo test chat::tree chat::prompt`. Expected: FAIL.
- [ ] **Step 3:** Implement. A condensation applies to a path when its `last_message_id` is on that path. Use the one whose `last_message_id` sits deepest. Messages up to and including `last_message_id` are replaced by one system message holding the summary.
- [ ] **Step 4:** Run tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(chat): conversation tree and prompt assembly`.

---

### Task 8: Honest memory: usage, warnings, condense

**Files:**
- Create: `src-tauri/src/chat/memory.rs`
- Test: in-file tests with `FakeEngine` and a temp `Store`

**Interfaces:**
- Consumes: `Engine`, `prompt::assemble`, `tree::path_to`, `insert_condensation`.
- Produces:
  - `struct MemoryUsage { used: u32, capacity: u32, reserved_for_reply: u32 }` with `fn fraction(&self) -> f32` (used / (capacity − reserved)).
  - `enum MemoryState { Ok, Warn, NeedsCondense, TooBig { needed: u32, available: u32 } }`.
  - Constants: `WARN_AT = 0.80`, `CONDENSE_AT = 0.85`, `CONDENSE_TARGET = 0.50`, `KEEP_RECENT = 4`, `RESERVED_FOR_REPLY = 1024` (capped at a quarter of capacity).
  - `memory::measure(engine: &dyn Engine, msgs: &[ChatMessage]) -> Result<MemoryUsage>`.
  - `memory::check(usage: &MemoryUsage, next_input_tokens: u32) -> MemoryState`.
  - `memory::condense(store: &Store, engine: &dyn Engine, conversation: ConversationId, leaf: MessageId, system_prompt: &str) -> Result<Condensation>`.

- [ ] **Step 1:** Write the failing tests:

```rust
#[test] fn warn_from_80_percent() { assert_eq!(check(&usage(800, 2024, 1024), 0), MemoryState::Warn); }
#[test] fn condense_from_85_percent() { assert_eq!(check(&usage(850, 2024, 1024), 0), MemoryState::NeedsCondense); }
#[test] fn oversized_input_is_rejected() {
    assert_eq!(check(&usage(100, 2024, 1024), 5000), MemoryState::TooBig { needed: 5000, available: 900 });
}
#[tokio::test] async fn condense_keeps_system_prompt_and_recent_turns() {
    /* 12 messages; after condense, assemble() keeps the system prompt + last 4 messages verbatim */
}
#[tokio::test] async fn condense_brings_usage_under_target() {}
#[tokio::test] async fn condense_keeps_originals_in_db() { /* all 12 messages still readable */ }
#[tokio::test] async fn condense_is_atomic() {
    /* FakeEngine errors mid-summary → no condensation row, Err returned, conversation unchanged */
}
#[tokio::test] async fn condense_with_too_few_messages_errors_plainly() {
    /* only system + 4 recent → AppError::CannotCondense; caller warns instead of truncating */
}
```

- [ ] **Step 2:** Run `cargo test chat::memory`. Expected: FAIL.
- [ ] **Step 3:** Implement. `condense` picks the oldest messages on the path after any existing condensation, up to (not including) the last `KEEP_RECENT`, growing the range until the projected usage ≤ `CONDENSE_TARGET`. It asks the engine for a summary with this fixed prompt (temperature 0.2, max 400 tokens), then writes the row in a single transaction only after the summary is complete:

```
Summarize the conversation below so it can replace the original messages.
Keep names, numbers, decisions, the user's preferences and any open questions.
Write it as short plain notes. Do not add anything that wasn't said.
```

- [ ] **Step 4:** Run tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(chat): memory measurement, warnings and condensing`.

---

### Task 9: Chat commands and streaming

**Files:**
- Create: `src-tauri/src/commands/{mod.rs,chat.rs}`, `src-tauri/src/chat/titles.rs`, `src-tauri/src/lib.rs` wiring (`AppState { store, door, supervisor, active_streams }`)
- Modify: `src/ipc/bindings.ts` (generated)
- Test: `src-tauri/src/commands/chat.rs` tests driving the service layer with `FakeEngine`

**Interfaces:**
- Consumes: Tasks 3, 6, 7, 8.
- Produces (Tauri commands, exported through tauri-specta):
  - `send_message(conversation_id: Option<i64>, parent_id: Option<i64>, text: String, attachment_ids: Vec<i64>) -> SendResult { conversation_id, user_message_id, assistant_message_id }`
  - `regenerate(assistant_message_id: i64) -> SendResult` (new sibling of the assistant message)
  - `edit_message(user_message_id: i64, text: String) -> SendResult` (new sibling of the user message, then a reply)
  - `stop_generation(assistant_message_id: i64) -> ()`
  - `get_thread(conversation_id: i64, leaf_id: Option<i64>) -> Thread { messages: Vec<ThreadMessage { message, siblings: SiblingInfo }>, condensations: Vec<CondensationMark { after_message_id, summary }>, memory: MemoryView { used, capacity, state } }`
  - `switch_branch(message_id: i64) -> Thread`
  - Event `chat://stream` with payload `{ assistant_message_id, kind: "token" | "done" | "error" | "condensed", text? }`.
- The service logic lives in `chat::service` functions taking `&Store, &dyn Engine` so it's testable without Tauri. Commands only unwrap state and call them.

- [ ] **Step 1:** Write the failing tests:

```rust
#[tokio::test] async fn send_streams_and_saves_complete_reply() { /* tokens arrive in order; final status Complete; content == joined tokens */ }
#[tokio::test] async fn stop_saves_partial_as_stopped() {}
#[tokio::test] async fn stream_error_marks_message_interrupted() { /* FakeEngine emits Error after 3 tokens → status Interrupted, partial content kept */ }
#[tokio::test] async fn regenerate_creates_sibling() { /* siblings count 2, active leaf = new one */ }
#[tokio::test] async fn edit_creates_user_sibling_and_reply() {}
#[tokio::test] async fn condenses_before_sending_when_needed() { /* usage at 0.9 → condensed event emitted before first token */ }
#[tokio::test] async fn too_big_message_is_refused() { /* AppError::TooBig, nothing inserted */ }
#[tokio::test] async fn first_exchange_sets_a_title() { /* title != "New page" after Done; ≤ 6 words */ }
```

- [ ] **Step 2:** Run `cargo test commands::chat chat::`. Expected: FAIL.
- [ ] **Step 3:** Implement. Flow for a send: insert the user message → assemble → measure → `check` (TooBig → error before any insert; NeedsCondense → `condense` then emit `condensed`; condense fails → emit a warning event and proceed without truncating, letting llama.cpp reject if it truly overflows) → insert the assistant message as `Streaming` → stream, batching DB content updates every 250 ms → final status. Keep `active_streams: Mutex<HashMap<MessageId, CancellationToken>>`. Titles: after the first Done, ask for "a title of at most 6 words for this conversation, no quotes" (max 16 tokens), trimmed; fall back to the first 6 words of the user message. Generate the TS bindings and commit them.
- [ ] **Step 4:** Run tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(chat): streaming chat commands with branches and condensing`.

---

### Task 10: Chat interface

**Files:**
- Create: `src/features/chat/{ChatView.tsx,MessageList.tsx,Message.tsx,Composer.tsx,InkMargin.tsx,BranchSwitcher.tsx,CondensedMark.tsx,useChatStream.ts,markdown.tsx}`, `src/features/conversations/{ConversationList.tsx,groupByDate.ts}`
- Create: `src-tauri/src/commands/conversations.rs` (`list_conversations(search: Option<String>)`, `rename_conversation`, `delete_conversation`)
- Test: co-located `*.test.tsx` / `*.test.ts`

**Interfaces:**
- Consumes: Task 9 commands and events, Task 2 shell and icons.
- Produces: `useChatStream(conversationId)` returning `{ thread, send, stop, regenerate, edit, switchBranch, streaming }`; `groupByDate(items, now): { label: "Today" | "Yesterday" | "Previous 7 days" | "Earlier", items }[]`; `<InkMargin fraction={number} state="ok"|"warn" marks={number[]} />`.

- [ ] **Step 1:** Read `craft-floor.md` again before writing UI.
- [ ] **Step 2:** Write the failing tests:

```ts
test("groups by Today / Yesterday / Previous 7 days / Earlier", () => { /* fixed now; 4 items land in 4 groups */ });
test("ink margin height follows memory fraction", () => { /* fraction 0.46 → fill style height 46% */ });
test("ink margin switches to warning at 0.8", () => { /* data-state="warn" */ });
test("composer shows memory used", () => { /* "46% memory used" */ });
test("branch switcher shows 2 of 3 and calls switchBranch", () => {});
test("condensed mark explains and reveals the summary on click", () => {
  /* text "Earlier messages condensed to make room"; click → summary visible */
});
test("streaming tokens append to the last assistant message", () => { /* mock event bus */ });
test("interrupted message offers Try again", () => {});
test("Enter sends, Shift+Enter adds a line, Esc stops", () => {});
test("assistant replies render in the reading serif", () => { /* className includes the reply style */ });
```

- [ ] **Step 3:** Run `pnpm vitest run src/features`. Expected: FAIL.
- [ ] **Step 4:** Implement to match the Moss mockup: conversation list (search box, "New page", date groups, rename/delete in a context menu built on Radix), message list (user bubbles in sans; assistant replies in Literata; code blocks highlighted by shiki with a theme built from tokens, plus a copy button), per-message actions (copy, regenerate, edit) on hover and keyboard focus, `BranchSwitcher`, `CondensedMark`, `InkMargin` along the left edge of the page, and the composer (autosizing textarea, attach button, "N% memory used", send/stop button). Stream text is announced through a polite, throttled live region. Skeleton rows while a thread loads. An empty state for a new page with three starter prompts.
- [ ] **Step 5:** Run tests. Expected: PASS. Run the app with a real model, have a 20-turn conversation, and check the ink margin, a forced condense (set a 2048 context in dev), branches, stop, and both themes against the craft floor. Fix what you see.
- [ ] **Step 6:** Commit: `feat(ui): chat view, conversation list, ink margin and branches`.

---

### Task 11: File attachments

**Files:**
- Create: `src-tauri/src/chat/attachments.rs`, command `attach_file(path: String) -> AttachmentInfo { id, filename, tokens, byte_size }` in `commands/chat.rs`
- Modify: `Composer.tsx` (attach button, drag-and-drop, chips with token counts)
- Test: in-file Rust tests with fixture files in `src-tauri/tests/fixtures/`; `Composer.test.tsx`

**Interfaces:**
- Consumes: `Engine::count_tokens`, `memory::check`.
- Produces: `attachments::extract(path: &Path) -> Result<Extracted { filename, text, byte_size }>` for `.txt .md .csv .json` and common code extensions (UTF-8; reject binary with `AppError::UnsupportedFile`) and `.pdf` (pdf-extract). Max file size 20 MB. Attachments are inserted into the user message as `<file name="...">\n...\n</file>` blocks during prompt assembly.

- [ ] **Step 1:** Write the failing tests:

```rust
#[test] fn extracts_markdown() {}
#[test] fn extracts_pdf_text() { /* fixtures/sample.pdf contains "quarterly" */ }
#[test] fn rejects_binary_file() { /* fixtures/image.png → UnsupportedFile with the file name in the message */ }
#[test] fn rejects_over_20mb() {}
```
```ts
test("attachment_too_big_is_blocked", () => {
  /* attach returns tokens > available → chip shows "Too big: needs 9,400, room for 3,100", send disabled */
});
```

- [ ] **Step 2:** Run tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(chat): text and PDF attachments with size checks`.

---

### Task 12: First run

**Files:**
- Create: `src-tauri/src/commands/first_run.rs`, `src/features/first-run/{FirstRun.tsx,KeyMissingScreen.tsx,steps/Welcome.tsx,steps/Hardware.tsx,steps/Download.tsx,steps/Updates.tsx,steps/Calibrate.tsx}`
- Modify: `lib.rs` (on launch: `Store::open_or_create` → `KeyMissing` routes to `KeyMissingScreen`; no installed model → `FirstRun`)
- Test: `first_run.rs` tests; `FirstRun.test.tsx`, `KeyMissingScreen.test.tsx`

**Interfaces:**
- Consumes: Tasks 3, 4, 5, 6.
- Produces commands: `app_status() -> AppStatus { kind: "key_missing" | "needs_setup" | "ready" }`, `hardware_report() -> HardwareView { summary, recommendation: Recommendation, alternatives: Vec<CatalogModel> }`, `start_model_download(model_id: String)`, `cancel_model_download()`, event `setup://download { downloaded, total, bytes_per_sec, state: "running" | "done" | "error", message? }`, `set_update_checks(enabled: bool)`, `run_calibration() -> Calibration`, `reset_after_key_loss() -> ()` (calls `Store::wipe`, keeps models). Settings keys: `update_checks` (bool, default false), `default_model_id`, `calibration`.

- [ ] **Step 1:** Read `craft-floor.md` and the impeccable `onboard.md` reference.
- [ ] **Step 2:** Write the failing tests:

```rust
#[tokio::test] async fn successful_download_registers_model_and_sets_default() {}
#[tokio::test] async fn failed_download_registers_nothing() {}
#[tokio::test] async fn app_status_reports_key_missing() {}
#[test] fn update_checks_default_off() {}
```
```ts
test("welcome says everything stays on this computer", () => {});
test("hardware step shows the summary sentence and the recommended model", () => {});
test("download shows size, speed and time left, and can pause", () => {});
test("download error explains and offers Try again", () => {
  /* message for DiskFull names the space needed; no terminal or code shown */
});
test("updates step defaults to off", () => {});
test("KeyMissingScreen explains and requires typing RESET before wiping", () => {});
test("finishing lands on a new page with starter prompts", () => {});
```

- [ ] **Step 3:** Run tests. Expected: FAIL.
- [ ] **Step 4:** Implement the flow from spec §6.1: Welcome → Hardware (summary + recommended card + "Choose another") → Download (calm progress, pause/resume, plain errors for offline, disk full, checksum, antivirus blocking the engine) → Updates question (off by default, saved setting only; the updater itself is Plan 4) → Calibrate (load model, `calibrate::run`, ~10 s, skippable) → new page. If the engine fails to start with GPU layers, retry once with `-ngl 0` and say "Running on the processor. Replies will be slower." The key-missing screen explains what happened in plain words, offers "Start fresh" (type RESET to confirm), and keeps downloaded models.
- [ ] **Step 5:** Run tests. Expected: PASS. Then delete your local data folder and do the full first run on the dev PC with the real default model. Time it from launch to first reply and put the time in the commit message.
- [ ] **Step 6:** Commit: `feat(first-run): hardware check, guided download, calibration, key recovery`.

---

### Task 13: Settings, privacy controls and the network log

**Files:**
- Create: `src-tauri/src/commands/{settings.rs,privacy.rs}`, `src/features/settings/{Settings.tsx,NetworkLog.tsx,DataControls.tsx}`
- Modify: `StatusBar.tsx` (live activity from `net://activity`)
- Test: Rust command tests; component tests

**Interfaces:**
- Consumes: `NetDoor::activity`, `network_log::list`, `Store::wipe`, settings repo.
- Produces commands: `get_settings() -> SettingsView { theme, text_size, reading_width, update_checks, show_advanced, context_override: Option<u32> }`, `update_settings(patch: SettingsPatch)`, `network_log(limit: u32) -> Vec<NetLogEntry>`, `export_conversation(id: i64, format: "markdown" | "json", dest: String)`, `export_all(format, dest_dir: String)`, `delete_all_data(also_models: bool)`; event `net://activity`.

- [ ] **Step 1:** Write the failing tests:

```rust
#[test] fn export_markdown_includes_active_branch_only() {}
#[test] fn export_json_round_trips_tree() { /* includes all branches and condensations */ }
#[test] fn delete_all_removes_db_key_and_optionally_models() {}
```
```ts
test("network log lists entries with host, purpose and time", () => {});
test("empty network log says nothing has left this computer", () => {});
test("status bar shows activity while a request is in flight", () => {});
test("advanced settings are hidden until Show advanced is on", () => {});
test("delete all data requires confirmation and says it cannot be undone", () => {});
```

- [ ] **Step 2:** Run tests. Expected: FAIL.
- [ ] **Step 3:** Implement. Settings page sections: Appearance (theme, text size, reading width), Privacy (network log, update checks toggle, a plain explanation of what encryption protects against per spec §6.6), Your data (export, delete all), Advanced (context size override; hidden by default). Exports go through the Tauri dialog plugin's save picker.
- [ ] **Step 4:** Run tests. Expected: PASS.
- [ ] **Step 5:** Commit: `feat(settings): privacy controls, network log, export and delete`.

---

### Task 14: End-to-end tests and the first installer

**Files:**
- Create: `e2e/wdio.conf.ts`, `e2e/first-run.e2e.ts`, `e2e/chat.e2e.ts`
- Modify: `.github/workflows/ci.yml` (e2e job), `src-tauri/src/catalog.rs` (env override `MOSS_CATALOG_OVERRIDE` for tests, debug builds only)
- Test: the e2e specs themselves

**Interfaces:**
- Consumes: the whole app. The catalog override points first run at a local `httpmock`-style static server serving the SmolLM2-135M test GGUF, so e2e never hits the internet.

- [ ] **Step 1:** Write the e2e specs:

```ts
it("first run: welcome → hardware → download → updates off → new page", async () => {});
it("chat: send, see streamed reply, stop, regenerate, switch branch", async () => {});
it("memory: with context forced to 2048, a long chat shows the condensed mark", async () => {});
it("privacy: network log shows exactly the one model download", async () => {});
it("restart keeps the conversation and it is searchable", async () => {});
```

- [ ] **Step 2:** Run `pnpm e2e` (builds debug app, runs WebdriverIO with `tauri-driver` and `msedgedriver` matching the WebView2 version). Expected: all pass. Fix app bugs they find in the owning module, with a unit test for each.
- [ ] **Step 3:** Add the e2e job to CI (Windows). Run `pnpm tauri build` and confirm the NSIS installer installs, launches, and uninstalls cleanly on the dev PC (unsigned is fine here; signing is Plan 4).
- [ ] **Step 4:** Commit: `test(e2e): first run, chat, memory and privacy paths; first installer`.

---

## Spec coverage for Plan 1

| Spec | Task |
|---|---|
| §6.1 install and first run | 12, 14 |
| §6.2 chat, branches, attachments, list/search/rename/delete, titles | 7, 9, 10, 11 |
| §6.2 per-conversation model switch | Plan 2 (needs the library) |
| §6.3 honest memory | 6 (context sizing), 8, 9, 10 |
| §6.4 library, HF search | Plan 2 (Plan 1 ships the two-entry catalog) |
| §6.5 compare + leaderboard | Plan 3 |
| §6.6 privacy: offline, door, log, CSP, localhost engine, SQLCipher, secure delete, export, delete all | 1, 3, 4, 6, 13 |
| §6.6 passphrase mode | Plan 2 |
| §6.7 updates (opt-in setting) | 12, 13 (updater itself: Plan 4) |
| §6.8 presets | Plan 2; appearance in 2, 13 |
| §6.9 accessibility | 2, 10, 12, 13 (keyboard, focus, live region, contrast, reduced motion) |
| §7 identity, anti-slop | Global Constraints, 2, 10, 12 |
| §8 architecture, typed IPC, CI, ARCHITECTURE.md | 1, 9 |
| §9 installer | 14 (signing, README, site: Plan 4) |
