# Handoff: Moss (local chat app)

Written 2026-11-27. Repo: `Documents/LocalChat`, branch `plan-1-core` (off `main`).

## What this is
A free, open-source Tauri 2 desktop app for chatting with local LLMs. It's a showcase project: the README tells the "built with Claude Code" story, and the app itself must show no AI tells. It's for newcomers first, with depth for power users. "Moss" is the working name, with a sage-green identity.

## Decided (see the spec for detail)
- **Spec (approved):** `docs/superpowers/specs/2026-11-27-local-chat-app-design.md`
- **Plan 1, the core experience (14 tasks):** `docs/superpowers/plans/2026-11-27-plan-1-core-experience.md`
- **Stack:** Tauri 2.12 with a Rust core, React + TypeScript, and a bundled llama.cpp `llama-server` sidecar (Vulkan). Storage is SQLCipher with the key in Windows Credential Manager.
- **Pillars:**
  - honest memory: the ink-margin meter, and condensing old turns instead of cutting them
  - privacy users can check: offline by default, one logged network door, a network log page
  - layered customization
  - a curated model library
  - a blind-compare leaderboard in v1 (single-turn, with "Keep chatting with this one")
- **Design:** the Moss mockup lives at `.superpowers/brainstorm/33140-1795766815/content/moss-v3.html`. Fonts are Hanken Grotesk (UI) and Literata (replies). All UI work goes through the `impeccable` skill (guidance only, never its CLI).
- **Platform:** Windows first, macOS in v1.1. No deadline.
- **Testing:** the dev PC is a Ryzen 7 7730U with integrated graphics and 16 GB of RAM, and there's no other hardware. Discrete-GPU and Mac testing goes through a volunteer beta.
- **Your tasks before launch:** set up code signing (Microsoft Trusted Signing) and confirm the final name.

## Execution state (subagent-driven development)
- Ledger (read this first when resuming): `.superpowers/sdd/2026-11-27-plan-1-core-experience/progress.md`. It holds the pre-flight scan and rulings R1–R5.
- **Task 1 (scaffold, tooling, CI):** done and reviewed, commit `8dc8bd1`.
- **Task 2 (design tokens, fonts, app shell):** started but **not finished**. Its implementer stopped when the previous session ended. Uncommitted work is on disk: `src/app/`, `src/design/`, `src/icons/`, plus edits to `src-tauri/tauri.conf.json`, `src/App.tsx` and `src/main.tsx`. Ruling R5 also applies here: verify that `pnpm tauri dev` works with the CSP, and add a `devCsp` that allows only `localhost:1420` if needed.
- **Tasks 3–14:** not started.

## Next steps
1. Resume Task 2. Either continue it from the partial files, or discard them and re-dispatch from the brief at `.superpowers/sdd/.../task-2-brief.md`. Then run its task review.
2. Continue Tasks 3–14 in order, following the dispatch → review → fix-loop cycle and logging each step in the ledger.
3. After Task 14, run the whole-branch review on the most capable model, then finish the branch.
4. Then write Plan 2 (model library, Hugging Face search, presets, passphrase mode), Plan 3 (compare and leaderboard), and Plan 4 (updater, signing, name and logo, landing page, README, beta).

## Loose ends
- The brainstorm mockup server (port 59162) is no longer running.
- Task 1 review minors are not fixed: TypeScript uses a `^` pin, an unused `serde` dependency (Task 3 will use it), the `server.ws` line in the Vite config, and Node globals in tsconfig types.
- CI has never run, because there's no GitHub remote yet.
