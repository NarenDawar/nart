# Architecture

Nart is a Tauri 2 desktop app that chats with language models running on the same computer.
Nothing leaves the machine unless the user starts it: a model, add-on or engine download, a
Hugging Face search, a message sent with Web on, an update check or install, or a remote engine.
Connections (MCP servers) are separate programs the user adds; their own traffic is outside
Nart's control.

## The processes

1. **Tauri main process (Rust).** Owns storage, encryption, the network door, downloads,
   hardware detection and the engine supervisor. All trust-sensitive work lives here.
2. **Webview (React + TypeScript).** Interface only. It talks to Rust through typed Tauri
   commands and events, and has no direct network access (the CSP in `tauri.conf.json` allows
   only `ipc:` and `http://ipc.localhost`).
3. **`llama-server` sidecar.** Started, health-checked, restarted and stopped by the engine
   supervisor. It binds `127.0.0.1` on a random free port with a per-session random `--api-key`.
   Rust talks to it over localhost HTTP and relays streamed tokens to the webview as events.

4. **Connections**, only if the user adds them. Each MCP server is a child process in a Windows job
   object, so it ends with Nart. Nothing starts until the user has seen the exact command line.

## Module map

```
src-tauri/
  Cargo.toml, tauri.conf.json, build.rs, capabilities/default.json
  binaries/                 llama-server sidecar (fetched, git-ignored)
  engine.lock               pinned llama.cpp build + sha256
  src/
    main.rs, lib.rs         app setup, state wiring, command registration
    brand.rs                display name constant
    error.rs                AppError (serializable to the UI)
    commands/               thin Tauri commands, one file per area
    store/                  encrypted database, migrations, key manager, repos
    net/                    NetDoor + Purpose, resumable checksummed downloads
    hardware/               HardwareInfo, GPU detection, calibration, recommendations
    engine/                 Engine trait, sidecar supervisor, llama client, context sizing,
                            router (which engine serves a page), remote engine and its
                            connection codes, optional CUDA build
    library/                model library: catalog fit, Hugging Face search, model folder
    compare/                blind comparisons: two runs, the random A/B mapping, votes
    updater/                opt-in updates: latest.json, minisign check, NSIS install
    rag/                    project folders: indexing, search model, retrieval
    tools/                  tools the model can call: sums, date, folder files, web
    mcp/                    Connections: config, processes, approvals, MCP client
    voice/                  dictation: recording, speech model, whisper.cpp in-process
    summon.rs               the global shortcut that shows or hides the window
    chat/                   branch tree, prompt assembly, memory and condensing, titles,
                            attachments
    catalog.rs              loads catalog/models.json
catalog/models.json         curated model catalog
remote/kaggle/              notebook that runs a remote engine on Kaggle
brand/                      logo sources and the scripts that build the icons
scripts/                    fetch-engine, the no-direct-HTTP check, release scripts
site/                       the landing page (GitHub Pages)
src/
  main.tsx, brand.ts
  ipc/                      generated typed bindings (committed)
  design/                   tokens.css, base.css, self-hosted fonts
  app/                      shell, sidebar, status bar, theme
  features/                 chat, conversations, first-run, settings, library, presets,
                            remote, compare, unlock, projects, connections, voice, canvas
  dev/mockTauri.ts          mocked backend for MOSS_MOCK_IPC=1 (scenes via ?scene=)
  icons/                    restyled icon subset, one stroke weight
e2e/                        end-to-end specs
.github/workflows/ci.yml    typecheck, lint, format, tests, clippy, e2e on Windows
.github/workflows/release.yml  signed release from a tag (docs/RELEASING.md)
```

## One door to the network

No code outside `net::NetDoor` may make an outbound network call. Every request goes through
the door with a declared `Purpose`, and every call is written to the network log the user can
read in Settings. Programs added under Connections are outside this rule: they are not our code,
and the network log says it does not list them. There are no CDNs, remote fonts, telemetry or crash reporting. The only
other traffic is Rust talking to its own sidecar on `127.0.0.1`. `scripts/check-no-direct-http.ps1`
fails the build if `reqwest` is used anywhere else. This is also why the updater is our own:
`tauri-plugin-updater` makes its own requests.

## Updates

`updater/` reads the `latest.json` that the release workflow publishes, offers a newer version
(a pre-release only to people already on one), downloads the installer through the door,
checks its minisign signature against the key in `updater/key.rs` and requires the signed
version to match the offered one, then runs the NSIS installer in passive mode and exits.
Nothing is downloaded until the user presses Install and restart.

## Compare

A comparison runs two models on the same question under the `COMPARE_SLOT` stream slot, so
delete-all-data and the updater wait for it like a page's reply. Which model is A is chosen at
random and stored. Until the user votes, events, status lines and error messages never name
either model.

## Stable identity

Internal names never change, even if the product is renamed:

- bundle identifier `dev.localchat.app`
- data folder name `localchat`
- credential-store service `dev.localchat.app`, account `db-key`
- Rust package `localchat` (library crate `localchat_lib`)

The display name ("Nart") lives in exactly one constant per side: `src-tauri/src/brand.rs`
and `src/brand.ts`. The `productName` in `tauri.conf.json` mirrors it because the bundler needs
a literal.

## Checks

`pnpm typecheck`, `pnpm lint`, `pnpm format:check`, `pnpm test`, then `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings` and `cargo test` from `src-tauri/`. CI runs all of
them on every push and pull request.
