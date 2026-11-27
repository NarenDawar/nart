# Architecture

Moss is a Tauri 2 desktop app that chats with language models running on the same computer.
Nothing leaves the machine unless the user asks for a download.

## The three processes

1. **Tauri main process (Rust).** Owns storage, encryption, the network door, downloads,
   hardware detection and the engine supervisor. All trust-sensitive work lives here.
2. **Webview (React + TypeScript).** Interface only. It talks to Rust through typed Tauri
   commands and events, and has no direct network access (the CSP in `tauri.conf.json` allows
   only `ipc:` and `http://ipc.localhost`).
3. **`llama-server` sidecar.** Started, health-checked, restarted and stopped by the engine
   supervisor. It binds `127.0.0.1` on a random free port with a per-session random `--api-key`.
   Rust talks to it over localhost HTTP and relays streamed tokens to the webview as events.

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
    engine/                 Engine trait, sidecar supervisor, llama client, context sizing
    chat/                   branch tree, prompt assembly, memory and condensing, titles,
                            attachments
    catalog.rs              loads catalog/models.json
catalog/models.json         curated model catalog
scripts/fetch-engine.ps1    downloads the pinned engine build
src/
  main.tsx, brand.ts
  ipc/                      generated typed bindings (committed)
  design/                   tokens.css, base.css, self-hosted fonts
  app/                      shell, sidebar, status bar, theme
  features/                 chat, conversations, first-run, settings
  icons/                    restyled icon subset, one stroke weight
e2e/                        end-to-end specs
.github/workflows/ci.yml    typecheck, lint, format, tests, clippy on Windows
```

Not every folder exists yet; later tasks in the plan add them.

## One door to the network

No code outside `net::NetDoor` may make an outbound network call. Every request goes through
the door with a declared `Purpose`, and every call is written to the network log the user can
read in Settings. There are no CDNs, remote fonts, telemetry or crash reporting. The only
other traffic is Rust talking to its own sidecar on `127.0.0.1`.

## Stable identity

Internal names never change, even if the product is renamed:

- bundle identifier `dev.localchat.app`
- data folder name `localchat`
- credential-store service `dev.localchat.app`, account `db-key`
- Rust package `localchat` (library crate `localchat_lib`)

The display name ("Moss") lives in exactly one constant per side: `src-tauri/src/brand.rs`
and `src/brand.ts`. The `productName` in `tauri.conf.json` mirrors it because the bundler needs
a literal.

## Checks

`pnpm typecheck`, `pnpm lint`, `pnpm format:check`, `pnpm test`, then `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings` and `cargo test` from `src-tauri/`. CI runs all of
them on every push and pull request.
