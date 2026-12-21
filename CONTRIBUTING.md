# Contributing

Thanks for looking. Nart is small and opinionated, so open an issue before a large change and we can agree on the shape first. Bug fixes, hardware reports and clearer wording are welcome any time.

## Hardware reports

The most useful thing during the beta. In Nart, open Settings, About, press **Copy hardware report**, and paste it into a new issue with the "Hardware report" template. Say what felt slow or broke. The report holds no pages, file paths or user name.

## Setting up

Follow "Build from source" in the [README](README.md). On Windows there are two traps. Strawberry Perl must come before Git's Perl on `PATH`. Voice dictation builds whisper.cpp, which needs CMake, the MSVC C++ tools and LLVM (for libclang); if Strawberry's own CMake comes first on `PATH`, set `CMAKE` to the real one (for example `C:\Program Files\CMake\bin\cmake.exe`).

For interface work you do not need the engine at all:

```powershell
$env:MOSS_MOCK_IPC = "1"; pnpm dev
```

Then open `http://localhost:1420/?scene=chat`. The scenes are listed at the top of `src/dev/mockTauri.ts`. Add `&theme=dark` to check the dark theme.

## Rules the code keeps

- **One door to the internet.** Every outbound request goes through `net::NetDoor` with a `Purpose`, so it shows in the network log. `scripts/check-no-direct-http.ps1` fails the build otherwise. No CDNs, remote fonts, analytics or crash reporting.
- **The CSP in `tauri.conf.json` does not change.**
- **Internal names stay put**: bundle id `dev.localchat.app`, data folder `localchat`, Rust package `localchat`. The display name lives in `src-tauri/src/brand.rs` and `src/brand.ts`.
- **Plain words in the app.** Short sentences, no jargon where a common word works, no em dashes. Error messages say what happened and what to do next.
- **Both themes.** Use the tokens in `src/design/tokens.css`, never raw colours.
- **Generated bindings.** After changing a Tauri command or event, run `UPDATE_BINDINGS=1 cargo test bindings_are_current` in `src-tauri` and commit `src/ipc/bindings.ts`.

## Before you open a pull request

```powershell
pnpm typecheck; pnpm lint; pnpm format:check; pnpm test
cd src-tauri; cargo fmt --check; cargo clippy --all-targets -- -D warnings; cargo test
```

CI runs the same on Windows, plus the end-to-end tests. Add a test for a bug fix that would have caught the bug.

## License

By contributing you agree that your work is released under the [MIT license](LICENSE).
