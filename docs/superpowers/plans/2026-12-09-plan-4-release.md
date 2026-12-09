# Plan 4: Release Implementation Plan

> **For agentic workers:** Orchestrated with the `opencode-delegate` skill: Claude plans and reviews, OpenCode implements the tasks marked **Implementer: opencode**. Claude implements the tasks marked **Implementer: Claude** (design, security, release plumbing). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Nart can be released: it has a final name check and a logo, a signed Windows installer built by CI from a tag, an opt-in updater that goes through the network door and checks signatures, an optional faster engine for NVIDIA cards, a hardware report for the volunteer beta, a README that tells the story, a short user guide and a landing page.

**Architecture:** The updater is our own small `updater` module, not `tauri-plugin-updater`, because the plugin makes its own HTTP requests and would break the one-door rule (spec §6.6). It reads the `latest.json` that `tauri-action` publishes, verifies the installer with the same minisign scheme Tauri uses (`minisign-verify`), and runs the NSIS installer. Signing happens only in the release workflow, through a second Tauri config file, so local builds stay unsigned. The CUDA engine is a pinned, checksummed download into the data folder, chosen at launch only on NVIDIA machines, with Vulkan as the fallback.

**Tech Stack:** As Plan 3, plus `minisign-verify` and `semver` (updater) and `zip` (unpacking the CUDA engine). Release: GitHub Actions, `tauri-apps/tauri-action`, Microsoft Trusted Signing through `trusted-signing-cli`. Landing page: static HTML and CSS in `site/`, GitHub Pages.

**Spec:** `docs/superpowers/specs/2026-11-27-local-chat-app-design.md` §6.6, §6.7, §7, §8.3, §8.5, §9, §11, §12. Plan 2 Task 14 (CUDA) moved here by the owner on 2026-12-09.

**Earlier plans:** Plans 1 to 3, merged to `main` and pushed. macOS (v1.1) is out of scope.

## Decisions (builder's calls; the owner may override)

1. **Own updater over the door.** Every update check and download shows in the network log, and `scripts/check-no-direct-http.ps1` keeps passing. Cost: about 300 lines we own instead of a plugin.
2. **Tauri's update format.** `latest.json` as `tauri-action` writes it, signatures from `tauri signer`. CI tooling stays standard and the key is a normal Tauri updater key.
3. **Update flow.** With checks on, Nart checks at launch if the last check was over 24 hours ago. A found update shows a quiet line in the sidebar foot and a card in Settings, Updates. Nothing downloads until the person presses "Install and restart". With checks off, "Check now" does one check.
4. **Channels.** One channel. A pre-release version (`1.0.0-beta.2`) is offered only to people already on a pre-release; stable versions are offered to everyone. During the beta every release is published as GitHub's "latest" release, because `releases/latest` skips releases marked pre-release.
5. **Manifest URL.** `https://github.com/NarenDawar/moss/releases/latest/download/latest.json`, a constant in `src-tauri/src/updater/mod.rs`. GitHub redirects renamed repos, so renaming `moss` to `nart` keeps old installs updating, as long as no new repo takes the name `moss`.
6. **Stable download name.** Each release also carries `Nart-Setup-x64.exe`, a copy of the versioned installer, so the landing page can link to `releases/latest/download/Nart-Setup-x64.exe`.
7. **Sign everything we ship.** The release workflow signs `llama-server` and its DLLs before bundling, then checks every `.exe` and `.dll` in the bundle is signed. Unsigned sidecars are what Norton quarantines.
8. **CUDA engine.** CUDA 12.4 build of the same pinned llama.cpp tag (`b12329`), plus its `cudart` package, both from the official release with sha256 in `engine.lock`. Offered only when an NVIDIA GPU is detected. If it fails to start, Nart goes back to Vulkan, remembers that, and says so once.

## Global Constraints

- **Internal identity never changes.** Bundle identifier `dev.localchat.app`, data folder `localchat`, credential entry `dev.localchat.app` / `db-key`, Rust package `localchat`. The display name lives only in `src-tauri/src/brand.rs`, `src/brand.ts`, `tauri.conf.json` (`productName`, window title) and the docs.
- **No outbound call except through `net::NetDoor`.** New `Purpose` values and labels, exactly: `UpdateDownload` → "update download", `EngineDownload` → "Downloading the faster engine". The CSP stays byte-exact.
- **Offline by default:** no update traffic unless checks are on or the person presses "Check now" or "Install and restart".
- **In-app copy and docs:** plain language, no em dashes in the app, notebook voice. All README, guide and site prose goes through the `human-writing` skill.
- **UI and design work reads `~/.claude/skills/impeccable/reference/craft-floor.md` first.** Guidance only; never run the `impeccable` CLI. Tokens from `src/design/tokens.css`; both themes; spec §7.4 bans apply to the logo and the site too.
- **Never commit a private key or secret.** Test signing keys are made in a temp folder during the test setup and only the public key and signatures are committed as fixtures.
- **Rust:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. **TS:** `pnpm typecheck`, `pnpm lint`, `pnpm format:check`, `pnpm test`. Regenerate `src/ipc/bindings.ts` (`UPDATE_BINDINGS=1 cargo test bindings_are_current`) after any command or event change.
- **Windows build:** Strawberry Perl first on PATH. Do not launch the real engine or the app on the dev PC (Norton). `MOSS_MOCK_IPC=1` for screenshots. Live checks are owner steps.
- **Commits** end with the session's attribution line. Never commit `docs/HANDOFF.md`.

## Review Focus

1. **No network, GitHub down, rate limited, or a 404 manifest.** "Check now" says plainly that it could not check and to try later; launch checks fail silently except for the log entry; the app never blocks on it. Pinned in Task 3 (`check_failure_is_plain_and_logged`).
2. **A tampered, truncated or wrongly signed installer.** Nothing runs; the file is deleted; the message says the download did not pass its check. Pinned in Task 3 (`tampered_installer_is_refused_and_deleted`, `other_key_is_refused`).
3. **Installing while a page or a comparison is writing.** Refused with "Wait for the reply to finish, then install." Pinned in Task 3 (`install_refused_while_writing`).
4. **CUDA engine installed but the NVIDIA driver is too old or the card is gone.** Falls back to Vulkan, remembers it, shows one plain note, and never loops. Pinned in Task 5 (`cuda_failure_falls_back_and_is_remembered`, `cuda_not_used_without_nvidia`).
5. **The hardware report leaks personal data.** It holds no user name, no file paths, no model file names from Hugging Face, no prompts. Pinned in Task 2 (`report_has_no_paths_or_user_name`).

---

### Task 1: Name check and logo

**Implementer: Claude** (design). **Files:** Create `brand/logo.svg` (mark), `brand/logo-16.svg` (hand-tuned for 16 px), `brand/wordmark.svg`, `brand/social-preview.svg` and its rendered `brand/social-preview.png` (1280×640), `docs/brand.md`. Replace everything in `src-tauri/icons/` (generated). Add `public/favicon.svg` and link it from `index.html`.

- [ ] **Step 1: Name check.** Search USPTO (TESS), EUIPO, the Microsoft Store, the Mac App Store, GitHub and the first two pages of a web search for "Nart" as software or AI. Write findings and links in `docs/brand.md` with one line per source. If a live mark in class 9 or 42 collides, stop and propose three alternatives to the owner; the internal identity does not change either way.
- [ ] **Step 2: Logo.** Read `.superpowers/brainstorm/*/content/moss-v3.html` and the tokens, then draw the mark: one idea, flat, in the sage palette, readable at 16 px, not a leaf or sparkle unless it earns it (spec §11, §7.4). Show the owner three options as a page in the browser pane at 16, 32, 128 and 512 px on both themes; build only the chosen one.
- [ ] **Step 3: Generate icons:** `pnpm tauri icon brand/logo.svg`. Check `icon.ico` holds 16, 24, 32, 48 and 256 px, and replace its 16 px frame with one made from `brand/logo-16.svg` if the scaled one blurs.
- [ ] **Step 4: Social preview:** render `brand/social-preview.svg` to PNG with `pnpm dlx @resvg/resvg-js-cli brand/social-preview.svg brand/social-preview.png --fit-width 1280`.
- [ ] **Step 5: Check** `pnpm tauri build --no-bundle` still compiles with the new icons (no launch). Commit `feat(brand): Nart logo and app icons`.

---

### Task 2: Hardware report for the beta

**Implementer: opencode.** **Files:** Create `src-tauri/src/hardware/report.rs`, `.github/ISSUE_TEMPLATE/hardware-report.yml`, `.github/ISSUE_TEMPLATE/bug.yml`, `.github/ISSUE_TEMPLATE/config.yml`, `src/features/settings/About.tsx`, `src/features/settings/About.test.tsx`. Modify `src-tauri/src/hardware/mod.rs` (`pub mod report;`), `src-tauri/src/commands/settings.rs` (command), `src-tauri/src/lib.rs` (register), `src/features/settings/Settings.tsx` (new last section "About"), `src/dev/mockTauri.ts`.

**Interfaces:**
- Produces: `hardware::report::render(r: &ReportInput) -> String`; `pub struct ReportInput { app_version: String, os: String, hw: HardwareInfo, engine_build: String, engine_kind: &'static str /* "Vulkan" | "CUDA" | "CPU" */, cpu_only_remembered: bool, calibration_tokens_per_sec: Option<f32>, active_model_size_bytes: Option<u64>, active_model_quant: Option<String>, context_tokens: Option<u32> }`; command `hardware_report() -> Result<String>`.
- Produces for Task 4: `<About />` section with id `set-about`, holding the version line and "Copy hardware report". Task 4 adds the update controls above the report button.

- [ ] **Step 1: Failing tests** in `report.rs`: `report_lists_every_field` (each label below appears with its value), `report_has_no_paths_or_user_name` (input with a GPU name and CPU name only; output contains no `\`, no `/Users`, no `%`, no `.gguf`, and not the value of the `USERNAME` env var), `report_rounds_sizes_to_gib` (16 GiB of RAM prints `16.0 GB`). Vitest `About.test.tsx`: `copies_the_report` (clicking "Copy hardware report" calls `navigator.clipboard.writeText` with the command's text and shows "Copied" for 2 s), `copy_failure_says_so` ("Could not copy. Select the text below and copy it." and the report shown in a read-only textarea).
- [ ] **Step 2: Run** `cargo test hardware::report` and `pnpm vitest run src/features/settings/About`. Expected: FAIL.
- [ ] **Step 3: Implement.** The report is Markdown, in this order, one `- Label: value` line each: Nart version, Windows version, CPU (name, threads), RAM (total), each GPU (name, vendor, dedicated memory, shared memory, integrated yes/no), Engine (build and kind), CPU-only remembered (yes/no), Speed check (tokens per second or "not run"), Current model (size and quant only, or "none"), Context (tokens). First line `## Nart hardware report`, last line `Nothing here was sent anywhere. You pasted it yourself.` The About section shows `Nart <version>`, one sentence "If you are testing Nart, paste this into a hardware report on GitHub.", and the button.
- [ ] **Step 4: Issue templates.** `hardware-report.yml`: title prefix `[hardware] `, a required textarea "Paste the hardware report from Settings, About", a dropdown "How did it run?" (Smoothly / Slow but usable / Too slow to use / Did not start), a textarea "Anything else?". `bug.yml`: what happened, what you expected, steps, the hardware report (optional). `config.yml`: `blank_issues_enabled: false`.
- [ ] **Step 5: Run** both test commands, then `pnpm typecheck; pnpm lint; pnpm format:check; cargo clippy --all-targets -- -D warnings`. Expected: PASS. Commit `feat(beta): hardware report and issue templates`.

---

### Task 3: Updater core (risky: signatures, running an installer)

**Implementer: Claude.** **Files:** Create `src-tauri/src/updater/mod.rs`, `manifest.rs`, `verify.rs`, `key.rs`, `src-tauri/tests/fixtures/updater/` (test public key, a small payload, its good signature, a signature from a second key). Modify `Cargo.toml` (`minisign-verify`, `semver`), `net/mod.rs` (`Purpose::UpdateDownload`), `commands/settings.rs` (commands), `lib.rs` (state, launch check, register), `scripts/check-no-direct-http.ps1` only if it needs to know the new module (it should not: the module uses the door).

**Interfaces:**
- `manifest::parse(bytes: &[u8]) -> Result<Manifest>`; `Manifest { version: semver::Version, notes: String, pub_date: Option<String>, url: Url, signature: String }`, taken from `platforms["windows-x86_64"]`. Refuses a non-https `url`.
- `manifest::is_offered(current: &Version, offered: &Version) -> bool`: `offered > current && (offered.pre.is_empty() || !current.pre.is_empty())`.
- `verify::check(bytes: &[u8], signature_b64: &str, pubkey_b64: &str) -> Result<()>`: base64-decode both to minisign text, `minisign_verify::{PublicKey, Signature}`, verify. Error copy: "The update did not pass its check, so it was not installed. Try again later."
- `key::UPDATE_PUBKEY: &str` (base64 minisign public key; the owner's real key replaces the placeholder in Step 7). `updater::MANIFEST_URL: &str` (Decision 5).
- `updater::check(door: &NetDoor, current: &Version) -> Result<Option<UpdateView>>` with `get_limited(.., Purpose::UpdateCheck, 64 * 1024)`.
- `updater::download(door, m: &Manifest, dir: &Path, progress: impl Fn(u64, Option<u64>), cancel) -> Result<PathBuf>`: streams to `dir/<version>/Nart-setup.exe.part` with `Purpose::UpdateDownload`, verifies, renames; deletes the part file on any failure.
- `updater::install(installer: &Path) -> Result<()>`: spawns the installer with the NSIS flags `tauri-plugin-updater` 2.x passes in passive mode (read its `src/updater.rs` at the version matching our `tauri` crate and copy them, with a comment linking the line); the caller then calls `app.exit(0)` so the exit hook stops the sidecar.
- Commands (specta): `check_for_update() -> Result<Option<UpdateView>>` (stores `update_last_check` as Unix seconds), `available_update() -> Option<UpdateView>`, `install_update() -> Result<()>`; event `UpdateProgress { downloaded: u64, total: Option<u64> }`. `UpdateView { version: String, notes: String, date: Option<String> }`.
- Launch: if `update_checks_enabled` and now minus `update_last_check` is over 86 400 s, spawn one check 30 s after the notebook opens; store a found update in `AppState` for `available_update`. Errors are logged, not shown.

- [ ] **Step 1: Fixtures.** In a temp folder: `pnpm tauri signer generate --ci -p "" -w <tmp>/a.key` and the same for `b.key`; write a 1 KiB payload; `pnpm tauri signer sign -k <tmp>/a.key -p "" payload.bin`, and the same with `b.key`. Commit `a.key.pub`, `payload.bin`, `payload.bin.sig` (key a), `payload.other.sig` (key b). Delete the temp folder.
- [ ] **Step 2: Failing tests:** `manifest_parses_tauri_action_format` (sample `latest.json` with `version`, `notes`, `pub_date`, `platforms.windows-x86_64.{signature,url}`), `manifest_without_windows_is_refused`, `manifest_rejects_http_url`, `prerelease_only_offered_to_prerelease` (1.0.0 → 1.1.0-beta.1 false; 1.0.0-beta.1 → 1.0.0-beta.2 true; 1.0.0-beta.2 → 1.0.0 true; 1.0.0 → 1.0.0 false), `good_signature_passes`, `other_key_is_refused`, `tampered_installer_is_refused_and_deleted` (download from a local test server serving the payload with one byte changed: error, and no file in the folder), `check_failure_is_plain_and_logged` (server answers 404, then refuses connection: `Network` error with plain text, two network-log rows with label "update check"), `check_goes_through_door` (row host and purpose), `install_refused_while_writing` (a reserved stream slot: "Wait for the reply to finish, then install."), `launch_check_only_when_enabled_and_stale` (off → no request; on and checked an hour ago → no request; on and 25 h ago → one request).
- [ ] **Step 3: Run** `cargo test updater`. Expected: FAIL.
- [ ] **Step 4: Implement** to the interfaces above. Use the test servers the `net` tests already use.
- [ ] **Step 5: Run** `cargo test`, `cargo clippy --all-targets -- -D warnings`, `./scripts/check-no-direct-http.ps1`, regenerate bindings. Expected: PASS.
- [ ] **Step 6:** Ask a fresh reviewer (most capable model) to review the module against Review Focus 1 to 3 before committing. Commit `feat(updater): signed updates through the network door`.
- [ ] **Step 7 (owner, before the first release):** the owner runs `pnpm tauri signer generate -w %USERPROFILE%\.nart\updater.key` with a passphrase, saves the private key and passphrase in their password manager (spec §12), adds them as the secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, and sends Claude the `.pub` contents, which go into `key.rs` in a one-line commit.

---

### Task 4: Updates in Settings and the sidebar

**Implementer: opencode**, then a Claude design pass with impeccable. **Files:** Create `src/features/settings/Updates.tsx`, `Updates.test.tsx`, `src/features/settings/useUpdate.ts`. Modify `About.tsx` (Task 2) to hold `<Updates />` above the report, `src/app/Sidebar.tsx` (a quiet foot line), `src/App.tsx` (pass the available update down), `src/dev/mockTauri.ts` (scenes `update-available`, `update-none`, `update-fail`, `update-installing`).

**Interfaces:**
- Consumes: `commands.getUpdateChecks/setUpdateChecks` (exist), `commands.checkForUpdate/availableUpdate/installUpdate`, `events.updateProgress` (Task 3).
- Produces: `useUpdate()` → `{ available: UpdateView | null, checking: boolean, result: "none" | "found" | "failed" | null, error: string | null, progress: { downloaded: number; total: number | null } | null, check(): void, install(): void }`.

Behaviour, exact copy:
- A switch "Check for updates automatically" (the first-run setting). Under it: "Nart only goes online for this when the switch is on, or when you press Check now. Each check shows in the network log."
- "Check now" button. While checking: "Checking..." and the button is disabled. Results: "You have the newest version." / the update card / the command's error text.
- Update card: "Nart <version> is ready to install", the notes as plain text (no Markdown rendering; the first 600 characters, ending in "..." when cut), and "Install and restart". During download: "Downloading the update, <n> of <m> MB" with a determinate progress bar; then the app closes.
- Sidebar foot, only while an update is available: a quiet text button "Update ready" above Settings that opens Settings at Updates.

- [ ] **Step 1: Failing tests:** `switch_reflects_and_sets_the_setting`, `check_now_shows_checking_then_none`, `check_now_shows_the_update_card`, `check_failure_shows_the_message`, `install_shows_progress`, `sidebar_shows_update_ready_only_when_available`.
- [ ] **Step 2: Run** `pnpm vitest run src/features/settings src/app`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `pnpm typecheck; pnpm lint; pnpm format:check; pnpm test`. Expected: PASS. Commit `feat(ui): update controls`.
- [ ] **Step 5 (Claude):** design pass in the browser pane over the four scenes, both themes, per craft-floor. Commit fixes as `fix(ui): ...`.

---

### Task 5: Optional faster engine for NVIDIA cards

**Implementer: opencode** for Steps 1 to 4 (lock entries, download and unpack), **Claude** for Steps 5 to 7 (engine choice and fallback). **Files:** Modify `src-tauri/engine.lock` (a `[cuda]` table), `scripts/fetch-engine.ps1` (ignore `[cuda]`), `Cargo.toml` (`zip`), create `src-tauri/src/engine/builds.rs`, modify `net/mod.rs` (`Purpose::EngineDownload`), `net/download.rs` (`download_file` takes a `purpose: Purpose` argument; existing callers pass `Purpose::ModelDownload`), `engine/sidecar.rs`, `commands/settings.rs`, `src/features/settings/Settings.tsx` (Advanced), `src/dev/mockTauri.ts`.

**Interfaces:**
- `engine.lock` `[cuda]`: `asset = "llama-b12329-bin-win-cuda-12.4-x64.zip"`, `sha256 = "<hex>"`, `size_bytes = <n>`, `cudart_asset = "cudart-llama-bin-win-cuda-12.4-x64.zip"`, `cudart_sha256`, `cudart_size_bytes`. The implementer downloads both from the `b12329` release once and records the real values.
- `builds::cuda_lock() -> CudaLock` (parsed at compile time with `include_str!("../../engine.lock")`); `builds::cuda_dir(data_dir: &Path) -> PathBuf` = `<data>/engines/cuda-b12329`; `builds::cuda_installed(dir) -> Option<PathBuf>` (path to `llama-server.exe` when present).
- `download_cuda_engine()` command: refuses without an NVIDIA GPU; downloads both zips with `download_file(.., Purpose::EngineDownload, ..)`, unpacks `llama-server.exe` and every `.dll` into `cuda_dir`, deletes the zips. Progress through the existing download event. `remove_cuda_engine()` deletes the folder (refused while the CUDA engine is running).
- `sidecar::choose_binary(bundled: &Path, cuda: Option<&Path>, hw: &HardwareInfo, cuda_failed: bool) -> (PathBuf, EngineKind)`: CUDA only when installed, an NVIDIA GPU is present and `cuda_failed` is false.
- Settings keys `engine_cuda_failed` (bool). `hardware_report` (Task 2) reports `engine_kind` from the binary actually running. Carried from Plan 2: clear `engine_cpu_only` when a GPU launch logs more than 0 offloaded layers.

- [ ] **Step 1: Failing tests:** `lock_parses_cuda_table`, `cuda_download_refused_without_nvidia`, `engine_download_is_logged_and_verified` (local server, label "Downloading the faster engine", bad checksum leaves nothing in `cuda_dir`), `unpack_keeps_only_server_and_dlls`.
- [ ] **Step 2: Run** `cargo test engine::builds commands::settings`. Expected: FAIL.
- [ ] **Step 3: Implement** the lock table, `builds`, the download and unpack, and the two commands.
- [ ] **Step 4: Run** the tests, `cargo clippy --all-targets -- -D warnings`, `./scripts/check-no-direct-http.ps1`. Expected: PASS.
- [ ] **Step 5 (Claude): Failing tests** `cuda_not_used_without_nvidia`, `cuda_chosen_when_installed_with_nvidia`, `cuda_failure_falls_back_and_is_remembered` (a CUDA launch that exits at once → Vulkan launch, `engine_cuda_failed` set, one note "The faster engine did not start on this PC, so Nart is using the standard one." and no second CUDA attempt), `gpu_offload_clears_cpu_only`.
- [ ] **Step 6:** Implement in `sidecar.rs` using the existing `with_cpu_fallback` pattern; then the Settings Advanced row, shown only with an NVIDIA GPU: "Faster engine for NVIDIA cards", "About <size> MB. Only helps NVIDIA graphics cards.", Download / Remove, and the failed note when set, with "Try it again" clearing `engine_cuda_failed`.
- [ ] **Step 7: Run** everything, regenerate bindings. Commit `feat(engine): optional CUDA engine for NVIDIA cards`. Live check is an owner/beta step (no NVIDIA card here).

---

### Task 6: Signed release workflow

**Implementer: Claude.** **Files:** Create `.github/workflows/release.yml`, `src-tauri/tauri.release.conf.json`, `scripts/check-release-version.ps1`, `scripts/sign-binaries.ps1`, `docs/RELEASING.md`.

**Interfaces:**
- `tauri.release.conf.json`: `{ "bundle": { "createUpdaterArtifacts": true, "windows": { "signCommand": "trusted-signing-cli -e %AZURE_SIGNING_ENDPOINT% -a %AZURE_SIGNING_ACCOUNT% -c %AZURE_SIGNING_PROFILE% -d Nart %1" } } }`. Check the exact `signCommand` syntax against the Tauri 2 Windows signing guide and its env-var expansion before committing.
- `check-release-version.ps1 -Tag v1.2.3`: fails unless the tag without `v` equals the version in `tauri.conf.json`, `package.json` and `src-tauri/Cargo.toml`.
- `sign-binaries.ps1`: signs every `.exe` and `.dll` in `src-tauri/binaries/` with `trusted-signing-cli`; `-Verify <folder>` instead checks every `.exe` and `.dll` under a folder with `Get-AuthenticodeSignature` and fails on any that is not `Valid`.

- [ ] **Step 1:** Write `check-release-version.ps1` and run it against `v0.1.0` (pass) and `v9.9.9` (fail).
- [ ] **Step 2:** Write `release.yml`: on push of tags `v*`; one Windows job with the same setup as `ci.yml`'s check job (Strawberry Perl, caches, fetch-engine); runs the version check; runs the full checks (`pnpm typecheck`, `pnpm lint`, `pnpm test`, `cargo test`); `cargo install trusted-signing-cli --locked`; `sign-binaries.ps1`; `tauri-apps/tauri-action@v0` with `args: --config src-tauri/tauri.release.conf.json`, `tagName: ${{ github.ref_name }}`, `releaseName: Nart ${{ github.ref_name }}`, `releaseDraft: true`, `prerelease: false`, `includeUpdaterJson: true`, env `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_TENANT_ID`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_SIGNING_PROFILE`; then installs the built setup silently into a temp folder (`/S /D=<tmp>`) and runs `sign-binaries.ps1 -Verify <tmp>`; then uploads a copy of the setup as `Nart-Setup-x64.exe` to the draft release with `gh release upload`. `permissions: contents: write`.
- [ ] **Step 3:** Lint the workflow with `actionlint` (download its pinned Windows release with sha256 into the scratchpad). Expected: no findings.
- [ ] **Step 4:** Local dry run of the updater artifacts: with a throwaway key in env, `pnpm tauri build --config src-tauri/tauri.release.conf.json` with `signCommand` removed by a temp copy of the file, and check that `*-setup.exe.sig` appears next to the setup. Do not launch it.
- [ ] **Step 5:** `docs/RELEASING.md`, for the owner: one-time setup (Trusted Signing account and identity check, the eight secrets, updater key backup), each release (bump the three versions, tag, wait for the draft, test the installer on a clean user, publish), and what to do if the updater key is lost (spec §12). Commit `ci: signed release workflow`.
- [ ] **Step 6 (owner):** push a tag `v0.2.0-rc.1` after setting the secrets, and check the draft release has the setup, its `.sig`, `latest.json` and `Nart-Setup-x64.exe`, all signed. Delete the draft afterwards.

---

### Task 7: README, user guide, contributing

**Implementer: Claude** (writing). **Files:** Rewrite `README.md`; create `docs/guide/` (`getting-started.md`, `models.md`, `memory.md`, `privacy.md`, `presets.md`, `compare.md`, `remote.md`), `CONTRIBUTING.md`, `docs/images/` (screenshots). Update `docs/ARCHITECTURE.md` for the compare and updater modules.

- [ ] **Step 1: Screenshots** from the mock UI in the browser pane at 1280×800, light and dark: first run, a chat with the ink margin, Settings, Models, Compare after a vote, the network log. Save as PNG under `docs/images/`, each under 300 KB.
- [ ] **Step 2: README** in this order: one-paragraph pitch, a screenshot, Download (the landing page and the latest release), what it does (five short items: private, honest memory, model library, blind compare, remote engine), privacy in plain words with what goes online and when, "Built with Claude Code" (the true story from the plan ledgers: how the specs, plans and reviews worked, what the owner decided, what was hard), build from source (keep the current section), tests, contributing link, license. Keep the uninstall note.
- [ ] **Step 3: Guide pages**, each under 600 words, matching the app's labels exactly.
- [ ] **Step 4:** Run the `human-writing` skill over every new page; check links with `pnpm dlx markdown-link-check README.md docs/guide/*.md CONTRIBUTING.md`. Commit `docs: README story, user guide and contributing`.

---

### Task 8: Landing page

**Implementer: Claude** (impeccable, Persuade mode). **Files:** Create `site/index.html`, `site/style.css`, `site/download.js`, `site/fonts/` (the app's self-hosted fonts), `site/img/` (from Task 7 screenshots, the logo, `og.png` from Task 1), `.github/workflows/pages.yml`.

- [ ] **Step 1:** Read impeccable's Persuade guidance and craft-floor. One page: name and one-line promise, the download button, three or four sections showing the app (screenshots, not illustrations), privacy in plain words, "Built with Claude Code" linking to the README section, footer with GitHub and license. No external requests of any kind: no CDN, analytics, remote fonts or embeds.
- [ ] **Step 2:** `download.js`: Windows → `https://github.com/NarenDawar/moss/releases/latest/download/Nart-Setup-x64.exe` with "Download for Windows"; macOS → disabled button "Mac version coming later" and a "Watch the repo" link; anything else → "Download for Windows" plus a line that Nart runs on Windows for now. The page works with JavaScript off (Windows link as the default).
- [ ] **Step 3:** Check in the browser pane at 375, 768 and 1280 px, both color schemes, keyboard only, and with reduced motion. Lighthouse accessibility 100 and no network requests outside the page's own files.
- [ ] **Step 4:** `pages.yml`: on push to `main` touching `site/**`, deploy `site/` with `actions/upload-pages-artifact` and `actions/deploy-pages`. Commit `feat(site): landing page`.

---

## Owner steps (cannot be done here)

- Confirm the name after Task 1's check; choose the logo option.
- Make the repo public (GitHub Pages and public release downloads need it) and decide whether to rename it to `nart` (Decision 5 keeps updates working either way).
- Set up Microsoft Trusted Signing (identity verification takes days, so start first), then the release secrets (Task 6), and back up the updater key (Task 3 Step 7).
- First signed release candidate (Task 6 Step 6), then install it on this PC: the signed sidecar should no longer be quarantined by Norton. Then run the never-run checks: the e2e suite (`pnpm e2e`), a timed first run, one real comparison with two models, the Kaggle remote notebook, the passphrase rekey with the real Credential Manager, and close the window to see the engine stop.
- Volunteer beta: publish `v1.0.0-beta.1`, share the issue template, and collect hardware reports from NVIDIA, AMD and Intel GPU owners, including one CUDA engine test.

## Spec coverage for Plan 4

| Spec requirement | Task |
|---|---|
| §11 name check, logo, `.ico`, favicon, social preview (`.icns` regenerated, macOS later) | 1 |
| §12 volunteer beta with a "copy hardware report" button and issue template | 2 |
| §6.7 opt-in updater, signed manifests on GitHub Releases, "Check now", checks in the network log | 3, 4 |
| §6.6 one door to the internet still holds | 3, 5 |
| §8.3 optional CUDA build from settings | 5 |
| §8.5 tagged releases build, sign and publish installers and update manifests | 6 |
| §9 code signing before public launch; §12 release key backup | 6, owner |
| §9 README, user guide, contributor docs | 7 |
| §9 landing page on GitHub Pages with OS detection | 8 |
