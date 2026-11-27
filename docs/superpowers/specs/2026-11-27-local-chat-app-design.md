# Local chat app: design

Working name: **Moss** (placeholder until the brand step; see section 11).
Date: 2026-11-27. Status: draft for owner approval.

## 1. Intent

A free, open-source desktop app for chatting with AI models that run entirely on the user's own computer.

Why it exists: it's a showcase project. The owner wants people who download it to react with "I can't believe one person built this with Claude Code." That sets the bar at a finished product, not a demo. It needs polish you notice in the first minute, code that holds up when someone reads the repo, and the full package: installer, updates, logo, landing page, docs.

The README openly tells the "built with Claude Code" story. The app itself carries no trace of AI authorship and must not look AI-generated (section 7.4).

## 2. Audience

- **Primary: newcomers** who have never run a local model. The bar for them: double-click the installer, and two minutes later they're chatting with an AI on their own computer. No account, no terminal, no jargon.
- **Secondary: power users** who already know Ollama or LM Studio. They should find real depth (sampling controls, Hugging Face search, presets, the leaderboard) without it getting in the newcomer's way.

## 3. Goals, non-goals, anti-goals

**Goals**
1. The easiest first run of any local-model app, while also being open source. Reviews in Nov 2026 rank LM Studio and Msty easiest to start with, but both are closed source; Jan is open source but rated rougher. That gap is our spot.
2. Honest about small models: the user always knows how full the model's memory is, and nothing is cut off silently.
3. Privacy users can check, not just a claim.
4. Customizable in a few deep layers, with good defaults so newcomers never have to touch them.
5. A codebase that's maintainable and pleasant to read: clear module boundaries, tests, CI.

**Non-goals (v1)**
- Accounts, sync, cloud backends, telemetry, any server we host.
- Payments. The app is free, and the model library is a free catalog, not a store.
- Linux as a first-class target (best effort only).
- Being an agent platform or IDE.

**Anti-goals (failure even if it technically works)**
- It looks or reads as AI-generated ("AI slop").
- A newcomer hits a terminal, a config file, or an unexplained error in the first-run path.
- The app contacts the network without the user knowing.
- A settings page with hundreds of toggles and no finished core.
- It feels like a techy tool rather than a calm, private notebook.

## 4. Constraints

- Platforms: Windows first (the owner develops and tests there). macOS is the second release (v1.1), so nothing in the design may be Windows-only without a macOS counterpart planned. Linux best effort.
- Fully local by default. The app works with the network unplugged once a model is installed.
- Open source under the MIT license (builder's call between MIT and Apache-2.0; MIT is the default).
- Every model we bundle or recommend by default must have a permissive license verified on its official model card (Apache-2.0 or MIT preferred; custom licenses like Gemma's only after reading the terms).
- GitHub release assets max out at 2 GB per file, which rules out putting a 4B model inside the main installer.
- The app has to leave as much RAM and VRAM as possible for the model.

## 5. Approaches considered

**Shell**
- **A. Tauri 2 (Rust core, React + TypeScript interface). Chosen.** The app is about 10–20 MB with low memory use, which leaves resources for the model. Rust owns the trust-sensitive parts (storage, encryption, network, engine process). Costs: a steeper language, and the interface renders in the OS webview (WebView2 on Windows, WKWebView on macOS), so it must be tested on both.
- B. Electron (TypeScript everywhere). One language and identical rendering everywhere, but an installer of roughly 150 MB or more, higher memory use, and a "bloat" reputation that works against the showcase goal.
- Ruled out: separate native apps per OS (two codebases); Python desktop toolkits (painful packaging, clunky feel).

**Engine (one sensible option):** bundle llama.cpp's `llama-server` as a sidecar process. Newcomers install nothing extra, and we get the low-level control our features need: exact token counts, context size, and grammar or JSON-schema constrained output. Requiring Ollama would add a separate install and take that control away. If a power user already runs Ollama, we can detect it and offer it as an extra backend (v1.x).

**Interface stack:** React + TypeScript (Vite), styled with hand-written CSS on design tokens (CSS variables, CSS modules). No off-the-shelf component kit and no Tailwind defaults, because stock kits are a main source of the look every AI-built app shares. Accessible headless primitives (for example Radix) are fine for behavior, as long as we do all the styling.

## 6. Product: v1.0 scope

### 6.1 Install and first run
1. A small installer (NSIS through Tauri's bundler) with no model inside. A second "offline" installer that bundles a 1–2B model is a v1.x nice-to-have.
2. A welcome screen in plain language: what the app is, that everything stays on this computer.
3. **Hardware check:** detect GPU(s), VRAM, system RAM, free disk space and CPU features, then summarize it as a human sentence ("Your PC has an NVIDIA RTX 3060 with 12 GB of graphics memory, which is good for small and medium models").
4. **Model recommendation:** one default pick. The candidate is Qwen3.5-4B (reported as Apache-2.0 with native tool calling; confirm on the official card before committing). PCs below a threshold get a smaller model instead. "Choose another" opens a short list. Thresholds are set by the builder from measurement.
5. **Download:** a calm progress screen with size, speed, time remaining, and pause/resume. Downloads resume after interruption and are checked against the published checksum.
6. **Updates question:** "Check for updates automatically?" (off unless the user turns it on; see 6.7).
7. **Quick calibration:** a short benchmark generates a few dozen tokens to measure speed on this machine. It feeds the "runs well on your PC" estimates.
8. Land in a new chat with a few gentle starter prompts.

Every failure in this path (no disk space, download failed, GPU not supported, antivirus blocked the engine) has a plain-language message and a way to recover. A CPU-only fallback must always work.

### 6.2 Chat
- Streaming replies, Markdown rendering, syntax-highlighted code blocks with a copy button.
- Stop generating, regenerate, edit any earlier user message.
- **Branching:** editing or regenerating creates a sibling branch. The message shows a "2 of 3" switcher. Data is stored as a tree (section 8.4). The full tree view comes in v1.x.
- Attach text, Markdown, code or PDF files. Their text goes into the conversation (no retrieval/RAG in v1). If a file wouldn't fit in the remaining memory, say so before sending.
- Conversation list grouped by date, with search across titles and message text, rename and delete. Titles are generated locally by the model after the first exchange and can be edited.
- A per-conversation model and preset, switchable mid-chat (the switch is marked in the transcript).

### 6.3 Honest memory (context) handling
- The context size is chosen automatically from the model's maximum and the free VRAM/RAM, and power users can override it.
- **Ink margin:** a thin line in the left margin of the conversation fills as context use grows. The composer shows "46% memory used." At about 80% the margin shifts to a warning tint with a one-line explanation.
- **Condense, don't cut:** before the context overflows, the oldest turns (never the system prompt or the last few turns) are summarized by the active model into a "condensed note" that replaces them in the prompt. The original messages stay in the database and stay visible. A mark in the margin and a quiet line ("Earlier messages condensed to make room") show where it happened, and clicking it shows the condensed note. If condensing isn't possible, warn before any truncation. Never truncate silently.
- Token counts come from the engine's tokenizer, not estimates.

### 6.4 Model library
- A **curated catalog** shipped inside the app as data, updated with app releases, so browsing it needs no network call. Each entry is a card with a plain-language description ("Good for writing and everyday questions"), the license, download size, and a **fit badge**: "Runs well," "Runs, but slowly," or "Too big for this PC." The badge comes with an estimated speed from the calibration and the memory model in 6.4.1.
- **Hugging Face search** (user-initiated, logged in the network log) for power users: GGUF repos, pick a quantization, with the same fit estimate.
- **Installed models:** size on disk, last used, delete, set as default.
- Models are GGUF files stored in a user-visible folder that can be changed in settings.

6.4.1 The fit estimate combines model file size, context size (KV cache), and measured speed from calibration. The exact formula is left to the builder, but it must be checked against real measurements on at least two GPU classes and the CPU-only path.

### 6.5 Personal leaderboard (blind compare)
- A "Compare" mode: one prompt goes to two installed models. Answers show as **A** and **B** with the model names hidden until the user votes: A better, B better, tie, or both bad.
- If both models can't fit in memory together, they run one after the other (unload, load), with a clear "loading the second model" state.
- Compare is **single-turn**: one prompt, two answers, one vote. It's stored in its own tables, separate from the conversation tree. After voting, a **"Keep chatting with this one"** button turns the prompt and the chosen answer into a normal conversation with that model. (Owner decision.)
- Ratings build a per-user ranking (Elo or Bradley-Terry, builder's call) shown on a Leaderboard page, with optional category tags on prompts ("writing," "coding," "questions") for per-category rankings.
- After a few votes, the leaderboard suggests switching the default model when another one keeps winning.
- All of it is stored locally and can be exported.

### 6.6 Privacy users can check
- **Offline by default.** The app makes no outbound connections unless the user takes an action that clearly needs one (downloading a model, searching Hugging Face) or has turned on update checks. No telemetry, crash reporting, remote fonts or CDNs. Fonts and icons ship inside the app.
- **One door to the internet:** all outbound HTTP goes through a single Rust client that records every request (time, host, purpose, bytes) to the **network log**. The log is a page in settings, and the status bar reads "On this computer only" whenever nothing is in flight. The webview's Content Security Policy blocks all external connections, so the interface can't bypass the door.
- The engine binds only to `127.0.0.1` on a random port and requires a per-session token, so other local apps can't use it.
- **Encrypted at rest:** the database uses SQLCipher. By default the key is a random 256-bit key held in the OS credential store (Windows Credential Manager, later the macOS Keychain). An optional passphrase mode derives the key with Argon2id and asks for it at launch. The settings screen says plainly what each mode protects against (the default protects a stolen or copied disk; the passphrase also protects against someone using your logged-in PC). If the passphrase is lost, the data cannot be recovered, and the app says so before you set one.
- **Real deletion:** `secure_delete` is on, with periodic `VACUUM`. "Delete all data" wipes the database, the key, and optionally the downloaded models.
- **Export:** a conversation, or everything, to Markdown or JSON.

### 6.7 Updates
- Tauri's updater plugin with signed update manifests, hosted on GitHub Releases.
- Only checks if the user opted in (asked during first run, changeable in settings). Every check appears in the network log.
- If update checks are off, settings has a "Check now" button.

### 6.8 Customization (v1 layers)
- **Presets:** named bundles of system prompt + sampling parameters (temperature, top-p, top-k, min-p, repeat penalty, max tokens) + context size. A few are built in ("Balanced," "Precise," "Creative"), and users can create, duplicate, export and import their own.
- **Appearance:** light, dark, follow system; text size; reading width.
- The interface hides advanced fields until "Show advanced" is turned on (remembered), so newcomers see a short, friendly settings page.

### 6.9 Accessibility
Full keyboard operation (including the conversation list and the compare vote), visible focus rings in the palette, screen-reader labels and live regions for streaming text (polite, throttled), WCAG AA contrast in both themes, honoring reduced-motion settings, and resizable text.

## 7. Identity and design

### 7.1 Feel
Calm and trustworthy, like a private notebook rather than a techy tool. Warm and welcoming the way Claude feels, but in its own color. The standard AI-chat layout stays (conversation list on the left, conversation in the middle, message box at the bottom), so nobody has to relearn anything.

### 7.2 Chosen direction: Moss
The owner picked **Moss**: muted sage green on soft neutrals, in a light (daytime) and a dark (evening) theme. Reference mockup: `.superpowers/brainstorm/*/content/moss-v3.html`. Starting tokens from the mockup (to be refined in the design pass):

| Token | Light | Dark |
|---|---|---|
| ground | #F3F4EE | #191C18 |
| panel (sidebar, user bubble) | #E7EBE1 | #20241F |
| panel-hi (hover, selected) | #DCE2D4 | #2A3029 |
| ink (text) | #1E2520 | #E3E6DD |
| ink-2 (secondary) | #56614F | #A7B09F |
| ink-3 (tertiary) | #606A59 | #8A9483 |
| line | #D3D9CB | #2F352E |
| accent | #3F6B3B | #9BBE91 |
| margin fill | #668C5E (was #6C9264, 2.93:1 on panel) | #6F9566 |
| accent-soft (pressed, primary text-button hover) | #DDE6D6 | #283326 |
| field (composer, inputs, menus, dialogs) | #FBFCF8 | #1F231E |
| on-accent (text on accent and danger) | = ground | = ground |
| selection (text selection) | #C5D8B9 | #3D5537 |
| danger / danger-soft | #9A3B2E / #F3E2DC | #E39A88 / #3A2723 |
| warning / warning-soft (also the margin near full) | #7A5A12 / #F0E8D2 | #D6B46C / #332D1D |

Code blocks use `--code-*` tokens (shiki css-variables theme) built from the palette; each passes 4.5:1 on panel. Tertiary ink (ink-3) is never put on panel-hi or accent-soft. The live values are in `src/design/tokens.css`.

### 7.3 Type and signature detail
- Interface font: one well-made sans (Hanken Grotesk in the mockup; final choice in the design pass). Avoid Inter and Geist.
- The AI's replies use a reading serif (Literata in the mockup), so answers read like notebook pages. User messages use the sans.
- All fonts are self-hosted inside the app (open licenses only).
- **Signature move:** the ink margin from 6.3. It's the one memorable visual idea, and it carries meaning.
- Language of the notebook, lightly applied: "New page," "On this computer only," "memory used." The builder keeps it tasteful and drops any metaphor that confuses.

### 7.4 Not AI slop
- All interface work goes through the `impeccable` skill (guidance-only install; read its reference files by hand, never run its CLI). Load `craft-floor.md` before UI edits.
- Banned unless a specific need earns it: purple/blue gradients, gradient text, sparkle or magic-wand iconography, emoji or Unicode glyphs as icons, glassmorphism, glowing halos, identical icon-plus-heading card grids, eyebrow labels above headings, untouched browser defaults (selection color, scrollbars, focus rings, caret).
- One drawn icon set with a single stroke weight (an open-licensed library such as Lucide, restyled to match, or custom SVG).
- Every interactive component has default, hover, focus, active, disabled, loading and error states. Skeleton loading, not spinners in the middle of content. Empty states that teach.
- Motion: 150–250 ms state transitions only, no decorative page-load choreography.
- Writing in the app, the README, docs and the landing page is plain and human. Run the `human-writing` skill over user-facing prose. In-app copy uses no em dashes.

## 8. Architecture

### 8.1 Processes
1. **Tauri main process (Rust):** owns storage, encryption, the network door, the downloads queue, hardware detection, and the engine supervisor.
2. **Webview (React):** interface only. Talks to Rust only through typed Tauri commands and events. Has no direct network access (CSP).
3. **`llama-server` sidecar:** started, health-checked, restarted and stopped by the engine supervisor. Rust talks to it over localhost HTTP (its OpenAI-compatible and native endpoints) and relays streaming tokens to the webview as events.

### 8.2 Rust core modules (one crate per area or modules in one crate; builder's call)
- `engine`: sidecar lifecycle, model load/unload, context sizing, tokenization, streaming, constrained output.
- `hardware`: GPU/VRAM/RAM/disk detection, calibration benchmark, fit estimates.
- `library`: curated catalog, Hugging Face search, downloads (resume, checksum), installed model registry.
- `store`: SQLCipher database, migrations, key management, export, secure delete.
- `net`: the single outbound HTTP client and network log.
- `chat`: conversation tree, prompt assembly from a branch path, condense logic, title generation.
- `compare`: blind compare sessions, rating math, leaderboard.
- `settings`, `updater`.
Command handlers stay thin and delegate to these modules, so the logic is testable without Tauri.

### 8.3 Engine builds
Ship the Vulkan build of llama.cpp on Windows (NVIDIA, AMD, Intel) plus a CPU fallback. An optional CUDA build downloads from settings for NVIDIA users. macOS uses Metal (v1.1). The llama.cpp version is pinned and recorded in the repo, and upgraded on purpose.

### 8.4 Data model (sketch; builder finalizes)
- `conversations` (id, title, created/updated, model_id, preset_id, pinned)
- `messages` (id, conversation_id, parent_id, role, content, created, model_id, token_count, is_condensed_note, condenses_range) as a tree via `parent_id`; the active branch is a path from the root.
- `attachments` (id, message_id, filename, extracted_text, byte_size)
- `models` (id, source, repo, file, quant, size, license, path, installed_at, last_used)
- `presets`, `compare_sessions`, `compare_votes`, `ratings`, `network_log`, `settings`
Schema changes go through numbered migrations with tests.

### 8.5 Repository layout and quality
- Monorepo: `src-tauri/` (Rust), `src/` (React), `catalog/` (curated model data), `docs/`, `site/` (landing page).
- Rust: `cargo fmt`, `clippy -D warnings`, unit tests per module, and integration tests that run a tiny GGUF test model against the real sidecar.
- TypeScript: strict mode, ESLint, Prettier, Vitest for logic and components.
- End to end: WebdriverIO with `tauri-driver` on Windows for the first-run, chat, condense and compare paths.
- CI (GitHub Actions): lint + test on Windows (and macOS from v1.1); tagged releases build, sign and publish installers and update manifests.
- Typed IPC: Rust types exported to TypeScript (for example with `specta`/`tauri-specta`), so the two sides can't drift.
- `docs/ARCHITECTURE.md` explains the process model and the module map for anyone reading the repo.

## 9. Distribution and the full package
- **Installer:** Tauri NSIS bundle for Windows. Code signing (for example Microsoft Trusted Signing, about $10/month) is set up before public launch so newcomers don't see an "unknown publisher" warning. Development builds can stay unsigned.
- **Updates:** signed manifests on GitHub Releases (6.7).
- **README:** what it is, screenshots/GIF, install, privacy explained plainly, the "built with Claude Code" story, architecture link, contributing.
- **Landing page:** a single static page (GitHub Pages) in the Moss identity, with a download button that detects the OS. Designed with `impeccable` in Persuade mode.
- **Docs:** a short user guide (models, memory, privacy, presets, leaderboard) and contributor docs.

## 10. Roadmap after v1.0
- **v1.1–1.x:** macOS build; slash commands and prompt templates with variables; MCP tools with grammar-constrained calls; draft-then-check for harder questions; full branch tree view; global quick-ask hotkey; image input for vision models; custom themes; offline installer with a bundled small model; Ollama as an optional backend.
- **Later, maybe:** a plugin API; optional cloud escalation that's off by default, chosen per chat, and marked whenever it fires.

## 11. Brand (to be done in the plan)
- The name is not final. "Moss" is the working name and the owner likes the green. Before committing to it, check for collisions with existing apps and trademarks and propose a short list if it's taken.
- The logo is designed in a brand step: a simple mark that works at 16 px (taskbar, tray) and as the app icon, in the Moss palette, and not a leaf cliché unless it earns its place. Deliverables: SVG source, Windows `.ico`, macOS `.icns`, favicon, social preview image.

## 12. Calls made during review (builder's calls, owner may override)
- **Milestone order:** core path first (first run, chat, honest memory, privacy and storage), then library and Hugging Face search, then compare and leaderboard, then updater, signing, brand, landing page and docs. Each milestone ends in a build that works end to end.
- **Stable internal identity:** the app uses a neutral internal identifier from day one (bundle id, data folder, credential-store entry name, updater endpoint path) that never changes when the public name does. Renaming the product then only touches display strings, icons and the repo name, with no data migration or orphaned encrypted data.
- **Release keys:** the Tauri updater private key lives as a GitHub Actions secret, with an offline backup in the owner's password manager. Losing it breaks updates for existing installs, so the plan includes a backup step. Code-signing account setup (identity verification) is an owner task, started well before launch and run in parallel with the build; it's not on the critical path for development.
- **Development hardware:** the owner's PC is a Ryzen 7 7730U laptop with integrated AMD Radeon graphics (shared memory) and 16 GB of RAM. That's a good stand-in for the typical newcomer laptop, so it's the primary test machine for the first run, the default-model threshold and the CPU/iGPU path. The owner has no other hardware (owner answer). Discrete-GPU (NVIDIA, AMD) validation of the fit estimates and the CUDA/Vulkan builds, plus all macOS testing for v1.1, therefore goes through a **volunteer beta** before public launch: a pre-release build with a built-in "copy hardware report" button whose output testers paste into a GitHub issue template. Nothing is sent automatically. Until then, fit estimates for discrete GPUs are marked as estimates in the code and tested against published llama.cpp benchmark numbers.
- **Timeline:** no deadline (owner answer). Milestones follow the order above, breadth before polish only within each milestone.

## 13. Left to the builder
Exact library choices within the stated stack, the fit-estimate formula, the condense trigger point and summary prompt, the rating algorithm, hardware thresholds for the default model, the final fonts and token refinements (within the Moss direction), the module split into crates, and the e2e harness details.
