# Feature 7: Connections (MCP)

Status: owner said "just dive in, make the calls yourself" (2026-12-18), so every call below is the builder's. The owner may override any of them.

## Intent

People who already use MCP servers with Claude Desktop or Cursor can plug the same servers into Nart: filesystem, git, a notes app, a database. Their tools join the tool loop from feature 6, so a local model can use them. The product word is **Connections**. "MCP" appears only in the help text and in the paste box.

The audience is power users, the r/LocalLLaMA crowd. Newcomers never meet this unless they open Settings.

## Goals

- Add a connection by pasting a Claude Desktop config (`{"mcpServers": {...}}`, one or many servers) or by filling in name / command / arguments / environment.
- Before the first start, Nart shows the exact command line it will run and warns that the program runs with the person's permissions and may use the internet. Nothing starts until the person confirms.
- Enabled connections start in the background when Nart opens, and when added or turned on. Each shows its status (starting, ready, stopped, or a plain failure).
- Each connection's tools are listed with a switch per tool and the connection's approximate token cost ("about 2,100 tokens of memory per message").
- **Every connection tool call asks first** with a card inside the reply: what wants to run, with what arguments, and buttons **Allow once / Always allow / Don't allow**. "Always allow" is remembered per tool. Built-in tools (feature 6) never ask.
- Connection processes die with Nart, crash included.

## Non-goals (v1)

- Remote MCP servers (HTTP / SSE). Local programs only.
- MCP resources, prompts, sampling, roots, elicitation. Tools only.
- A catalog of vetted servers, or installing Node/Python for the person.
- Per-project connection sets.
- Connections in blind compare, titles, About-you or condensing.

## Anti-goals

- A connection tool running without the person seeing and allowing it (unless they chose "Always allow" for that tool).
- A console window flashing up when a connection starts.
- Orphaned server processes after Nart quits or crashes.
- Connection tools silently eating most of a 4096-token context.
- Secrets in environment variables stored in plain text. They live in the encrypted database like everything else.

## Spike (2026-12-18, rmcp 3.16 client, `@modelcontextprotocol/server-filesystem` via npx, Windows 11)

- `().serve(TokioChildProcess::new(cmd)?).await?` connected, then `list_all_tools()` and `call_tool(CallToolRequestParams::new(name).with_arguments(obj))` worked. Text comes back in `result.content[i].as_text().text`. `is_error: Option<bool>`.
- `Command::new("npx")` **fails** on Windows (`npx` is `npx.cmd`). Resolving the command through PATH + PATHEXT to the full path fixes it. Rust's std then runs `.cmd` files with safe argument escaping.
- First connect took 23 s (npm download), later ones a few seconds. Startup must be in the background and never block a send.
- 14 tools, 8,477 characters of definitions, about 2,100 tokens. One typical server is about half of a 4096 context.
- rmcp's child transport is built on `process-wrap` 11.1. That crate has `JobObject` (kill-on-job-close), `KillOnDrop` and `CreationFlags` wrappers, which give us crash-safe cleanup and no console window.

## Approaches considered

1. **rmcp client, servers managed by a `mcp::Manager` in app state, tools merged into the feature-6 loop (chosen).** It's the official SDK and the spike proved it. The loop, budget and UI from feature 6 are reused.
2. Our own JSON-RPC over stdio. Fewer dependencies, but we would re-implement the protocol's version negotiation and pagination, and keep up with spec changes. Rejected.
3. A sidecar bridge (e.g. a Node process that hosts all servers). One more runtime to ship and get flagged by antivirus. Rejected.

## Design

### Config and storage

- Migration 013 `mcp_servers`:
  - `id`, `name` (unique, case-insensitive), `command`, `args` (JSON array), `env` (JSON object), `enabled`, `confirmed` (the person saw and accepted the command line)
  - `tools_cache` (JSON: last tool list with name, description, schema)
  - `disabled_tools` (JSON array of tool names), `always_allow` (JSON array of tool names)
  - `created_at`
- Paste parser accepts `{"mcpServers":{name:{command,args?,env?}}}` or a bare `{name:{...}}` map. A server entry with `url`/`type:"http"` is refused with "Nart can only run local connections for now." Names are trimmed, 1–40 characters, and must be unique.
- Changing command, args or env clears `confirmed`.

### Running

- `mcp::Manager` (in `AppState`) holds one entry per enabled+confirmed server, with status `Starting | Ready | Failed(plain) | Stopped`.
- Start: resolve the command (absolute path as given, else search PATH with PATHEXT on Windows), build `process_wrap::tokio::CommandWrap` with `JobObject`, `KillOnDrop` and `CreationFlags(CREATE_NO_WINDOW)`, set env, pipe stderr into a 50-line ring kept for diagnostics, connect with a 90 s timeout, list tools, save `tools_cache`.
- Plain failures: command not found → "Nart couldn't find <command>. Is it installed?"; exits or times out → "The connection stopped while starting." plus the stderr tail in diagnostics.
- A call to a dead server returns "The <name> connection isn't running." to the model. There is no auto-restart loop, only a Restart button.
- App exit stops all servers. The job object covers crashes.

### Tools in the loop

- Definitions: for every Ready server, each tool not in `disabled_tools` becomes `<server>__<tool>`. Names are sanitized to `[A-Za-z0-9_-]`, max 64 characters, with clashes deduped by suffix. The description is the server's, prefixed with `(<server>) `. Parameters come from the server's `input_schema` as given.
- Budget: if the connection definitions' estimated tokens (characters / 4) exceed a third of the page's context, they are left out of that message and a `Warning` notice says "Your connections' tools are too big for this model's memory. Turn some off in Settings → Connections." Built-in tools still go.
- Dispatch: a call whose name maps to a connection tool goes to the approval gate, then `call_tool` with a 120 s timeout.
- Result to text: text blocks joined with blank lines; images `[picture]`; other blocks `[other content]`; if there's no content but `structured_content` is present, that JSON is used. `is_error` gives `ok:false`. Output is cut like built-in tools. The label is `Used <tool> (<server>)`.
- Approval gate:
  - Unless the tool is in `always_allow`, emit `StreamKind::ToolAsk` (text = JSON `{callId, server, tool, arguments}`) and wait for `answer_tool_ask(reply id, call id, "once" | "always" | "deny")`. Stop cancels the wait. There is no timeout.
  - `always` adds the tool to `always_allow`.
  - `deny` sends the model "The person didn't allow this." with `ok:false`.
  - The pending ask is cleared on any answer, stop or error.

### UI

- **Settings → Connections** (after Tools):
  - Short help ("Connections let the model use other programs on this computer, through MCP…").
  - One row per connection: name, status dot + word, the on/off switch, a token estimate and an expand control. Expanded, the row lists the tools with switches and "Always allowed" badges that can be removed, plus Edit, Restart and Remove.
  - "Add a connection" opens a dialog with two tabs, "Paste config" and "Fill in". Saving shows the confirm step: the exact command line in mono and the warning, then "Run it" / "Cancel".
- **Approval card** in the reply, where the tool line would go:
  - The text "<server> wants to use <tool>".
  - Arguments as pretty JSON in the tool-output style, max 12 lines with a "Show all" option.
  - Three buttons: Allow once (primary), Always allow, Don't allow.
  - While the card waits, the reply's caret stops and the Stop button still works.

## Left to the builder

Exact copy beyond the strings above, CSS values (reuse the tool list and settings tokens), the status dot colours (reuse existing semantic tokens), and test names.
