<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/wordmark-dark.svg">
    <img src="brand/wordmark.svg" alt="Nart" height="80">
  </picture>
</h1>

<p align="center">
  <a href="https://github.com/NarenDawar/nart/releases/latest">Download</a> ·
  <a href="docs/guide/getting-started.md">User guide</a> ·
  <a href="LICENSE">MIT license</a>
</p>

Nart is a private AI chat app for Windows: a notebook for writing with a local AI model (LLM) that runs on your own PC. You write on a page, the model answers on the same page, and nothing leaves the computer unless you start something that needs the internet: no account, no cloud, no telemetry. It runs offline on [llama.cpp](https://github.com/ggml-org/llama.cpp) with GGUF models from Hugging Face, and it is free and open source under the MIT license.

![A page in Nart, with the ink line in the margin showing how much of the model's memory the page uses](docs/images/chat-light.png)

## Download

Get the installer from the [Nart website](https://narendawar.github.io/nart/) or from the [latest release](https://github.com/NarenDawar/nart/releases/latest). It needs Windows 10 or 11 (64-bit) and about 4 GB of free disk space for the first model. A graphics card helps but is not required.

The installer is not code signed yet, so Windows may show "Windows protected your PC" the first time you run it. Click **More info**, then **Run anyway**. If your antivirus quarantines `llama-server.exe` (the engine that runs the model), restore it and add an exception, or [build Nart from source](#build-from-source-windows). Updates are still checked: Nart only installs an update signed with its own key.

The first run checks what your PC can handle, downloads one model that fits, and times a short reply so the app can tell you honestly how fast it will be.

## What it does

- **Private by default.** Your pages live in an encrypted database on your PC. The key is held by Windows, or by a passphrase if you turn that on.
- **Honest memory.** A line in the margin fills like ink as the page uses up the model's memory. When it gets full, Nart condenses older messages and says so on the page instead of quietly forgetting.
- **A model library.** A short list of models picked for ordinary PCs, each with a plain note on whether it will run well on yours. You can also search Hugging Face for GGUF models.
- **Blind compare.** Ask two models the same question without seeing which is which, pick the better answer, then carry on chatting with the winner.
- **Pictures.** Paste a screenshot or attach a photo and ask about it. The Qwen3.5 models in the library can read pictures, after a one-time download.
- **Projects.** Give a group of pages their own instructions and a folder. Nart finds the passages in your files that fit each question and shows which files it used.
- **Canvas.** Keep one document open beside the chat. You edit it directly, and the model rewrites it when you ask.
- **Voice.** Dictate a message, or have a reply read aloud. Both run on your PC.
- **Web, one message at a time.** Turn on Web and the model can search and read pages for that message. It is off again for the next one.
- **Tools and Connections.** The model can do exact sums, check the date and open files in a project's folder. It can also use other programs through MCP, and Nart asks before each use.
- **A bigger model elsewhere.** If your PC is slow, Nart can connect to an engine on another computer, including a free Kaggle notebook that comes with the repo.

Screenshots, in light and dark, are in [docs/images](docs/images).

## What goes online, and when

Nart works without the internet. It goes online only for things you start:

| When                                                                         | Where                                                                | Why                                                                                         |
| ---------------------------------------------------------------------------- | -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| You download a model, or the add-on for pictures, folder search or dictation | huggingface.co and its file servers                                  | Fetch the file                                                                              |
| You search Hugging Face                                                      | huggingface.co                                                       | List models                                                                                 |
| You send a message with Web on                                               | DuckDuckGo or your own SearXNG server, and the pages the model opens | Search, and read those pages                                                                |
| Update checks are on, or you press Check now                                 | github.com                                                           | See if a new version exists                                                                 |
| You install an update                                                        | github.com                                                           | Download the signed installer                                                               |
| You download the faster engine for NVIDIA cards                              | github.com                                                           | Fetch llama.cpp's CUDA build                                                                |
| You use a remote engine                                                      | the address you gave it                                              | Send your messages there for replies, with any files and project passages that go with them |

Update checks are off unless you turn them on. Every request appears in Settings, Privacy, Network log, with the time, the website and the reason. All of them go through one part of the code, and the build fails if anything else tries to make a request.

**Connections are the exception.** They are separate programs that you add, and they can use the internet on their own. Nart cannot see or log what they send. It asks before the model uses one, unless you chose Always allow.

## Built with Claude Code

Nart was built by just me & Claude Code, Anthropic's coding agent. The owner decided what the app should be and made the design calls; Claude planned the work in stages, wrote most of the code and tests, and reviewed each change before it was merged.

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

## Questions

**Does Nart work offline?** Yes. Once a model is downloaded, chatting needs no internet connection.

**Is it free?** Yes, with no paid tier. The code is MIT licensed.

**Which models can it run?** Any GGUF chat model that fits your PC: Nart suggests a few that suit your hardware, and you can search Hugging Face for others.

**Do I need a graphics card?** No. Nart runs on the processor too; a graphics card makes replies faster.

**Does it work on macOS or Linux?** Not yet. Windows 10 and 11 (64-bit) only for now.

**Where are my conversations kept?** In an encrypted database on your PC (`%LOCALAPPDATA%\localchat`), never on a server.

## More

- [User guide](docs/guide/getting-started.md)
- [Contributing](CONTRIBUTING.md)
- [How the code is laid out](docs/ARCHITECTURE.md)
- [Releasing](docs/RELEASING.md)

## License

[MIT](LICENSE).
