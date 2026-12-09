# Nart

Nart is a notebook for writing with an AI model that runs on your own Windows PC. You write on a page, the model answers on the same page, and nothing leaves the computer unless you ask for it: no account, no cloud, no telemetry. It is free and open source under the MIT license.

![A page in Nart, with the ink line in the margin showing how much of the model's memory the page uses](docs/images/chat-light.png)

## Download

Get the installer from the [Nart website](https://narendawar.github.io/moss/) or from the [latest release](https://github.com/NarenDawar/moss/releases/latest). It needs Windows 10 or 11 (64-bit) and about 4 GB of free disk space for the first model. A graphics card helps but is not required.

The first run checks what your PC can handle, downloads one model that fits, and times a short reply so the app can tell you honestly how fast it will be.

## What it does

- **Private by default.** Your pages live in an encrypted database on your PC. The key is held by Windows, or by a passphrase if you turn that on.
- **Honest memory.** A line in the margin fills like ink as the page uses up the model's memory. When it gets full, Nart condenses older messages and says so on the page instead of quietly forgetting.
- **A model library.** A short list of models picked for ordinary PCs, each with a plain note on whether it will run well on yours. You can also search Hugging Face for GGUF models.
- **Blind compare.** Ask two models the same question without seeing which is which, pick the better answer, then carry on chatting with the winner.
- **A bigger model elsewhere.** If your PC is slow, Nart can connect to an engine on another computer, including a free Kaggle notebook that comes with the repo.

Screenshots of each, in light and dark, are in [docs/images](docs/images).

## What goes online, and when

Nart works without the internet. It goes online only for things you start:

| When                                         | Where                               | Why                                  |
| -------------------------------------------- | ----------------------------------- | ------------------------------------ |
| You download a model                         | huggingface.co and its file servers | Fetch the model file                 |
| You search Hugging Face                      | huggingface.co                      | List models                          |
| Update checks are on, or you press Check now | github.com                          | See if a new version exists          |
| You install an update                        | github.com                          | Download the signed installer        |
| You use a remote engine                      | the address you gave it             | Send your messages there for replies |

Update checks are off unless you turn them on. Every request appears in Settings, Privacy, Network log, with the time, the website and the reason. All of them go through one part of the code, and the build fails if anything else tries to make a request.

## Built with Claude Code

Nart was built by one person working with Claude Code, Anthropic's coding agent. The owner decided what the app should be and what to cut. Claude wrote the code, the tests and most of the documents. The app itself carries no sign of that; this section is the only place it is told.

The work ran in four stages. First a design spec, argued over until the owner agreed with it. Then four plans of 6 to 14 tasks each: the core notebook, the model library with presets and the remote engine, blind compare, and this release. Each plan started with a check for tasks that would collide, and every conflict got a written ruling. Each task went to a fresh agent that had only the plan to go on, and a separate reviewer then read the finished commit, usually sending back three to seven fixes. Plans 1 to 3 used cheaper models for mechanical tasks and the most capable one for anything touching engine lifetime, encryption keys, privacy or design. From the middle of Plan 3, a cheaper model run through OpenCode wrote the routine code while Claude planned, reviewed and wrote the security, release and design work itself.

The owner's calls shaped most of it. They wanted the app to feel like a notebook, chose the sage green palette, named it (Nart is short for their gamertag), picked the logo, asked for a way to run bigger models on weak laptops (which became the remote engine and the Kaggle notebook), cut a leaderboard from Compare, and moved NVIDIA support to the release plan. Claude's own choices are written down as "builder's calls", each with what it costs if it turns out wrong, so the owner could overrule any of them.

Some parts were harder than they look:

- **Antivirus.** Norton quarantined the unsigned llama.cpp engine on the development PC, so the app was never launched there. That is why releases sign every program and library they ship, and why most interface checks ran against a mocked backend in a browser.
- **The encrypted database.** SQLCipher builds its own OpenSSL, which needs a Windows-native Perl. Git's Perl fails with confusing errors. The fix is in the build notes below.
- **One door to the internet.** Every request goes through one logged client, and a script fails the build if anything bypasses it. Tauri's ready-made updater makes its own requests, so Nart has a small updater of its own that checks minisign signatures and refuses an installer signed for a different version.
- **Keeping compare blind.** Review caught the status bar saying "Loading" with a model's name mid-comparison, and error messages that named the model. Both now use neutral wording.
- **Memory that does not lie.** Early condensing dropped earlier summaries, and two system messages broke some models' chat templates. Each was caught in review and pinned with a test.
- **Slow PCs.** On processor-only machines the engine's hang detection restarted healthy servers that were still reading a long prompt. It now waits for real progress before deciding anything is stuck.

By the release plan the project had 536 Rust tests and 162 interface tests. Some things have not been tried for real yet: a timed first run on a real PC, the end-to-end suites, the Kaggle notebook, the passphrase change against the real Windows Credential Manager, and an update from one signed release to the next. The volunteer beta is meant to cover them.

## Build from source (Windows)

You need:

- Node.js 22 and pnpm 10
- Rust (stable), with the MSVC build tools
- **Strawberry Perl**, with its `bin` folders at the front of `PATH`

The database library (SQLCipher with a vendored OpenSSL) compiles with Perl. The Perl that comes with Git for Windows is not enough and the build fails with confusing OpenSSL errors. Install [Strawberry Perl](https://strawberryperl.com/) and put it first:

```powershell
$env:PATH = "C:\Strawberry\perl\bin;C:\Strawberry\c\bin;$env:PATH"
```

The first build of the database library takes several minutes. Later builds reuse it.

Then:

```powershell
pnpm install
./scripts/fetch-engine.ps1   # downloads the pinned llama.cpp engine
pnpm tauri dev               # run the app
pnpm tauri build             # build the installer
```

The installer is written to `src-tauri/target/release/bundle/nsis/`. It installs for the current user only. Local builds are not signed; signed releases come from the release workflow ([docs/RELEASING.md](docs/RELEASING.md)).

To work on the interface without the engine, run `MOSS_MOCK_IPC=1 pnpm dev` and open `http://localhost:1420`. Add `?scene=` to pick a state, for example `?scene=compare-voted&theme=dark`. The scenes are listed at the top of `src/dev/mockTauri.ts`.

### Uninstalling

Uninstalling Nart removes the program but **keeps your data**: your pages and the database (`%LOCALAPPDATA%\localchat`), and the encryption key for it, which Windows holds in Credential Manager (`dev.localchat.app`). To remove them too, open Nart first, go to Settings, Your data, and choose **Delete all data**. Then uninstall.

## Tests

```powershell
pnpm test           # interface tests
pnpm typecheck
pnpm lint
cd src-tauri; cargo test; cargo clippy --all-targets -- -D warnings
```

### End-to-end tests

`pnpm e2e` builds a debug copy of the app and drives it through its window with WebdriverIO. It needs:

- `tauri-driver`: `cargo install tauri-driver --locked`
- `msedgedriver` with the same version as the WebView2 runtime on your PC, from <https://developer.microsoft.com/microsoft-edge/tools/webdriver/>. Put its folder in `MOSS_E2E_EDGEDRIVER`, or on `PATH`.
- The test model (SmolLM2-135M-Instruct Q8_0, Apache-2.0). Set `MOSS_E2E_MODEL` to the file, or leave it in `%LOCALAPPDATA%\localchat-dev\` or `~/localchat-test-models/`.

The run uses a temporary data folder and a key kept in a file beside it, so it never touches your real notebook or the Windows Credential Manager. First run downloads the test model from a web server the test starts on `127.0.0.1`.

## More

- [User guide](docs/guide/getting-started.md)
- [Contributing](CONTRIBUTING.md)
- [How the code is laid out](docs/ARCHITECTURE.md)
- [Releasing](docs/RELEASING.md)

## License

[MIT](LICENSE).
