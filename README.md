# Moss

A notebook for writing with an AI model that runs on your own computer. Free and
open source. Your pages stay on this computer, and the app only goes online when
you ask it to, for example to download a model.

This is the early build. A fuller README, with screenshots and downloads, comes
with the first public release.

## Build from source (Windows)

You need:

- Node.js 22 and pnpm 10
- Rust (stable), with the MSVC build tools
- **Strawberry Perl**, with its `bin` folders at the front of `PATH`

The database library (SQLCipher with a vendored OpenSSL) compiles with Perl.
The Perl that comes with Git for Windows is not enough and the build fails with
confusing OpenSSL errors. Install [Strawberry Perl](https://strawberryperl.com/)
and put it first:

```powershell
$env:PATH = "C:\Strawberry\perl\bin;C:\Strawberry\c\bin;$env:PATH"
```

The first build of the database library takes several minutes. Later builds
reuse it.

Then:

```powershell
pnpm install
./scripts/fetch-engine.ps1   # downloads the pinned llama.cpp engine
pnpm tauri dev               # run the app
pnpm tauri build             # build the installer
```

The installer is written to `src-tauri/target/release/bundle/nsis/`. It installs
for the current user only and is not signed yet.

### Uninstalling

Uninstalling Moss removes the program but **keeps your data**: your pages and
the database (`%LOCALAPPDATA%\localchat`), and the encryption key for it, which
Windows holds in Credential Manager (`dev.localchat.app`). To remove them too,
open Moss first, go to Settings, Your data, and choose **Delete all data**.
Then uninstall.

## Tests

```powershell
pnpm test           # interface tests
pnpm typecheck
pnpm lint
cd src-tauri; cargo test; cargo clippy --all-targets -- -D warnings
```

### End-to-end tests

`pnpm e2e` builds a debug copy of the app and drives it through its window with
WebdriverIO. It needs:

- `tauri-driver`: `cargo install tauri-driver --locked`
- `msedgedriver` with the same version as the WebView2 runtime on your PC,
  from <https://developer.microsoft.com/microsoft-edge/tools/webdriver/>. Put
  its folder in `MOSS_E2E_EDGEDRIVER`, or on `PATH`.
- The test model (SmolLM2-135M-Instruct Q8_0, Apache-2.0). Set
  `MOSS_E2E_MODEL` to the file, or leave it in `%LOCALAPPDATA%\localchat-dev\`
  or `~/localchat-test-models/`.

The run uses a temporary data folder and a key kept in a file beside it, so it
never touches your real notebook or the Windows Credential Manager. First run
downloads the test model from a web server the test starts on `127.0.0.1`.
