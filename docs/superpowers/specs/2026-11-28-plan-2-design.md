# Plan 2 design: library, presets, passphrase, remote engine, and the name Nart

Status: draft for owner approval, 2026-11-28.
Parent spec: `docs/superpowers/specs/2026-11-27-local-chat-app-design.md` (called "the spec" below). Everything in the spec still holds unless this document says otherwise.

## 1. Intent and why

Plan 1 shipped the core: chat, honest memory, attachments, first run, privacy controls and the installer. Plan 2 makes the app useful beyond its first model and opens it to people whose computers are too weak for good models.

The owner's reasons, in their own words:

- **Remote engine:** "I want it to run bigger models on weaker computers, that's all."
- **Name:** "Nart, just a short version of my gamertag name."
- **Speed:** later plans should go faster than Plan 1, using cheaper models for mechanical work.

Everything else in this plan comes from the spec's v1 scope, which Plan 1 deferred: the model library (§6.4), the per-page model and preset switch (§6.2), presets (§6.8), passphrase mode (§6.6), and the optional CUDA build (§8.3).

## 2. Goals, non-goals, anti-goals

**Goals**

1. **The name Nart** everywhere a user can see it.
2. **Model library (spec §6.4).** This covers four things:
   - the curated catalog, with fit badges;
   - Hugging Face search, started by the user and logged;
   - installed models (size, last used, delete, set default);
   - a model folder the user can change.
3. **Per-page model and preset (spec §6.2).** Each page remembers its model and preset. Switching mid-page is allowed, and the switch is marked in the transcript.
4. **Presets (spec §6.8).** These are built-in and user-made. A user can create, duplicate, export and import them. Advanced fields stay hidden until "Show advanced" is on.
5. **Passphrase mode (spec §6.6).** The key is derived with Argon2id and asked for at launch. Before it is set, the app says plainly that a lost passphrase means lost data.
6. **Remote engine, a new feature (section 4 below).** It lets a weak PC chat with a bigger model running on a machine the user controls. The first supported machine is a free Kaggle notebook with two T4 GPUs.
7. **Fixes carried over from Plan 1's final review.** These must land in Plan 2:
   - On a slow, processor-only PC, the stream idle timeout can restart a healthy server partway through a long prompt. Only treat the server as hung once tokens have started, or once prompt progress is complete. On the processor path, also use a smaller batch size so progress arrives more often. Plan 1's ledger flagged this as the most important item.
   - Add a release log file in the data folder that rotates and has a size cap. Raw error causes go there; today `eprintln!` goes nowhere in release builds. Log with `{e:?}` or `log_detail()`, because `Display` now shows only the plain sentence.
   - Give the network-activity hook an initial snapshot. The status bar must not claim "on this computer only" while a request started before the bar mounted is still running.
8. **Optional CUDA engine build (spec §8.3).** NVIDIA users can download it from Settings. It is pinned, checksum-verified, and goes through the network door. Do this only if it fits. If the plan runs long, it moves to Plan 4 with a ledger note.

**Non-goals for Plan 2**

- Tools of any kind: web search, saving documents, MCP. These are on the roadmap.
- Compare and the leaderboard (Plan 3).
- Signing, the updater, the logo, the website and the README story (Plan 4).
- Automating Kaggle from inside the app (approach B, rejected in section 3).

**Anti-goals.** Any of these would count as failure, even if the feature technically works.

- A user could think a remote reply was produced on their own computer.
- Remote use turns on by itself, or stays on without the user knowing.
- The app depends on Kaggle in a way that breaks local chat when Kaggle is down or changes its rules.
- The connection secret ends up somewhere public, such as a notebook's saved output.
- A newcomer has to read documentation to use the library or presets.

## 3. Approaches considered for the remote engine

- **A. A general "connect to another engine" setting, plus a ready-made Kaggle notebook (chosen by the owner).**
  - The app knows nothing about Kaggle. It connects to any compatible engine: a Kaggle notebook today, the user's own gaming PC or server tomorrow.
  - The project publishes a notebook that does the hard part and prints one connection code.
  - Cost: the user starts the notebook by hand each session, which takes about two minutes.
- **B. The app drives Kaggle.** The user stores a Kaggle API key, and the app starts the notebook and connects by itself.
  - It would be smoother.
  - It was rejected: it means storing another secret, relying on undocumented Kaggle behaviour to find the tunnel address, a higher risk under Kaggle's terms, and breakage whenever Kaggle changes anything.

## 4. Remote engine design (owner decided approach A; details below are builder-proposed)

### 4.1 What the user does

1. In Settings, Advanced, the user opens "Use a bigger model on another computer". The screen explains in plain words what this means:
   - Replies are made on that computer, not this one.
   - The messages they send travel there over the internet.
   - Their pages are still stored, encrypted, on this computer.
2. It links to the Nart Kaggle notebook and gives three short steps:
   - Copy the notebook.
   - Turn on GPU T4 x2 and internet.
   - Press Run all.
3. The notebook ends by printing a **connection code**: one line holding the address and a secret key. The user pastes it into Nart.
4. Nart checks the connection, shows the model the remote engine offers, and adds it to the model picker under a "Remote" heading.

### 4.2 Labelling and privacy (the parts that keep the anti-goals true)

- Remote use is **off by default**. It is only used for pages where the user picks the remote model. A new page always defaults to the local default model.
- **While a page uses the remote model:**
  - a visible label near the composer says "Replies come from your remote engine, not this computer";
  - the status bar no longer shows "On this computer only" while a remote request is running;
  - each remote reply is marked in the transcript, the same way a model switch is.
- **Every remote request goes through the existing network door.** It uses a new purpose with plain wording, "Remote engine", and appears in the network log with host and time. The webview's content-security policy is unchanged: Rust makes the calls.
- **Who can read the messages:**
  - The settings screen and the notebook say plainly that the tunnel provider and Google can technically see the messages.
  - The connection uses HTTPS end to end as far as the tunnel allows.
  - The engine requires the secret key.
- **The connection code is a secret.**
  - The app stores it inside the encrypted database, never in plain settings.
  - The notebook generates a fresh random key each session. It tells the user not to save or publish a notebook version that contains the printed code.
  - If the notebook can avoid putting the code in saved output, it should, for example by only printing it in interactive mode. The builder decides how.
- **"Forget this engine"** removes the saved code.

### 4.3 How it behaves

- **The remote engine must be a llama.cpp `llama-server`.** That is what the notebook runs. The app needs its tokenize and props endpoints so the memory meter stays honest: context size comes from the server, and token counts come from the server's own tokenizer. Condensing, warnings, attachments and length limits all work exactly as they do locally. Generic OpenAI-compatible servers are out of scope, because they can't support honest memory.
- **When the session ends** (the 12-hour limit, used-up weekly hours, the notebook stopped, or the tunnel gone):
  - The next request fails with a plain message: "Your remote engine isn't reachable. It may have stopped. Start it again, or switch this page to a model on this computer."
  - That message offers one button that switches the page to the local default model.
  - No silent fallback. Switching to local is the user's click, and the transcript marks it.
  - Local chat is never blocked by a remote failure.
- **Timeouts are longer than local ones,** and are set by the builder. Remote prompt processing is fast, but the network adds delay. The stream must not count queue or network waits as a hang.
- **Titles and condensing for a remote page run on the remote engine.** Their tokens must match the page's model. They are logged like any other remote request.

### 4.4 The Kaggle notebook

- Lives in the repo at `remote/kaggle/nart-remote-engine.ipynb`, with a short README beside it.
- Runs a pinned llama.cpp version built with CUDA for the T4s. The builder picks build-from-source or an official binary, whichever is faster and checksum-verifiable.
- Offers a small, curated list of bigger models with clear licences, pinned revisions and sha256 checks. The builder picks the default, sized to fit two T4s (32 GB of VRAM in total) with a useful context.
- Generates a random key, starts `llama-server` on localhost with that key, and opens a tunnel.
  - Prefer a tunnel that needs no account (for example a Cloudflare quick tunnel).
  - If it needs an account token, the user pastes it into a Kaggle secret, never into the notebook text.
- Prints the connection code and a reminder about the session time limit.
- The notebook, not the app, is the only Kaggle-specific part. If Kaggle changes, only the notebook needs fixing.
- **Owner note on Kaggle's terms:** they don't explicitly ban this, but Kaggle can close accounts for violations. The notebook README says to use it within Kaggle's terms and accept that risk.

### 4.5 Fit badges and the picker

- The picker shows local models first, then a "Remote" group when an engine is connected.
- Remote models get a "Runs on your remote engine" badge instead of a local fit badge.
- If the remote engine is unreachable, its entry is shown greyed out with "Not connected", never hidden, so the user understands why a page can't reply.

## 5. Other parts (spec decided; builder-proposed details in brackets)

- **Name Nart.**
  - Change the product name, window title, every "Moss" in copy, the README, and the NSIS display name.
  - **Keep the internal app identifier `dev.localchat.app`**, the data folder name and the Credential Manager entry name. Changing them would orphan existing data and the stored key. [Rename the internal palette name "Moss" in code only if it's free; it isn't user-visible.]
  - Renaming the GitHub repo is the owner's action. The plan only updates links.
- **Library.** As spec §6.4. Fit-badge formula per §6.4.1, checked against the calibration numbers. [The Plan 1 finding about measuring on two GPU classes stays open. Kaggle can supply one class of CUDA numbers as a rough guide.] Hugging Face search goes through the door with purpose "Hugging Face search". Downloads reuse Plan 1's resumable, checksummed downloader.
- **Presets.** As spec §6.8.
  - The three built-in presets are "Balanced", "Precise" and "Creative". They can't be deleted, but they can be duplicated.
  - Export and import use a small JSON file. Imports are validated against the allowed ranges, and the app refuses imports with plain errors.
  - Plan 1's "Advanced context size" setting becomes part of the preset or a fallback; the builder decides, and says which.
- **Per-page model and preset.** Stored on the conversation row, as in the spec's data model. A switch adds a quiet transcript marker. Changing a page's model restarts the engine with that model if needed. The UI says "Loading <model>…" in the existing engine note.
- **Passphrase mode.** As spec §6.6.
  - Argon2id with parameters the builder chooses for roughly a one-second unlock on the dev PC.
  - Switching modes re-keys the database in place (SQLCipher `rekey`) and is tested for interruption safety.
  - Turning it off returns the key to Credential Manager.
  - The unlock screen follows the notebook voice. A wrong passphrase gets a plain message.
  - There is no recovery, and the app says so before the passphrase is set.
  - This is where key zeroizing (parked in Plan 1) lands.

## 6. Constraints carried from Plan 1

- All Plan 1 global constraints still apply: plain errors that name a recovery, notebook voice, tokens only in both themes, no AI-made tells, accessibility, one network door, CSP unchanged, debug-only seams.
- **The dev PC can't run the unsigned engine** (Norton). Live checks that need the engine either use CI (Windows runners, once pushed) or are listed as unverified. Never work around antivirus.
- **Remote engine testing.** The app side is tested with a local fake `llama-server` and recorded responses. One real Kaggle run by the owner is the live check, and the plan lists it as an owner step.
- **Use cheaper models for mechanical tasks.** Full reviews are for keys, the network, remote privacy labelling, data migration and engine lifetime.

## 7. Calls made after the builder check (my calls; the owner may override any of them)

1. **Remote traffic goes through the network door.**
   - Extend `NetDoor` with a streaming POST. The activity guard is held for the whole stream, and remote requests use a remote-tuned timeout policy.
   - The engine never gets its own outbound HTTP client, so the CI "one door" check stays as it is.
   - Every HTTP request gets its own log row (chat, tokenize, props), because the log must be complete.
   - The network log page groups runs of consecutive remote rows into one expandable line so it stays readable.
2. **HTTPS is required for remote engines, with one exception.**
   - Plain `http://` is accepted only for private local-network addresses (192.168.x, 10.x, 172.16–31.x, link-local, `.local`). Those show a warning that anyone on the same network could read the messages and the key.
   - `http://` to a public address is refused.
3. **Remote engines get a `remote_engines` table** with an id, a label, the encrypted connection secret, the last model name seen and the last context size seen.
   - v1 allows one saved engine at a time in the UI. The schema allows more.
   - A page refers to `(remote_engine_id, model name)`. If that engine is forgotten, or is now serving a different model, the page shows "Not connected" or "This engine now runs <other model>". The page offers to use the new model (which adds a transcript marker) or to switch to local.
   - Token counts are measured again at send time, as today, so stored counts never drive decisions.
   - Done as a numbered migration with tests.
4. **Context on remote pages comes only from the server.**
   - The local "Advanced context size" setting does not apply to remote pages.
   - `/props` is read again on every connect and before the first send after a reconnect.
   - If the context shrank, the normal measure-first flow condenses on the next send. Nothing is recalculated in the background.
5. **Passphrase mode starts the app locked.**
   - With a passphrase set, the app opens to an unlock screen. Nothing else runs until unlock: no database, no network-log writes, no engine start, no update check.
   - There is no attempt limit. Each wrong try adds a short, growing delay, capped at about 5 seconds.
   - Switching modes uses a two-step, crash-safe order:
     1. Rekey the database, keeping the old key available until the rekey is confirmed.
     2. Write the new key state (Credential Manager entry, or a "passphrase mode" marker).
   - On launch, the app detects a half-finished switch and tries both keys before showing an error.
   - A test simulates a crash at each step.
6. **The Kaggle notebook is written, reviewed and listed as unverified until the owner runs it once.**
   - The connection code has a version prefix (for example `nart1:`).
   - One spec file defines the code. Both the app's parser and a small test of the notebook's printing code check against it, so the format can't drift.
   - If the owner's run turns up a mismatch, that is an expected fix, not a failure.
7. **CUDA engine.** It is the last task of the plan and marked optional. If the plan has run past 14 tasks, or the owner wants to wrap up, it moves to Plan 4 with a ledger note.

## 8. Left to the builder

- Task order and size.
- Argon2id parameters.
- The tunnel tool.
- The notebook's model list and default model.
- Remote timeouts.
- Where the context override lives.
- How the connection code is encoded.
- Whether CUDA fits in this plan.

Each choice the builder makes is recorded as a ruling in the plan's ledger.
