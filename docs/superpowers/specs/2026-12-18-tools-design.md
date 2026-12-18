# Feature 6: Tools (tool calling)

Status: owner said "just dive in, pick the starter set yourself" (2026-12-18), so every call below is the builder's. The owner may override any of them.

## Intent

The model can stop part way through a reply, ask Nart to do something it is bad at (exact arithmetic, knowing today's date, opening a file in the project folder), get the answer, and carry on. All of it runs on this computer. Feature 7 (MCP) and feature 8 (web search) will add more tools to the same loop later, so this feature also builds the plumbing for them.

## Goals

- A tool loop in the reply: stream → the model asks for one or more tools → Nart runs them → their results go back → the model continues. At most 4 rounds per reply.
- Starter set (all local, no network):
  - `calculate(expression)`: exact arithmetic. Small models get sums wrong.
  - `current_time()`: date, weekday, local time and UTC offset. Models don't know the date.
  - `list_folder_files()` and `read_folder_file(path)`: only on project pages with an indexed folder. RAG (feature 4) already pulls in excerpts automatically. These let the model see which files exist and read one whole file.
- The person can see what was used. Under the reply, like the thinking block, one plain line per tool use ("Calculated 1234.5 * 87 / 3", "Checked the date and time", "Read notes/budget.txt"). Each line expands to show the result.
- One switch in Settings: "Let the model use tools", on by default.
- Memory accounting stays honest. The tool definitions count toward the memory check and the reply length, and each later round re-measures.

## Non-goals (v1)

- MCP, web search, code execution, writing files. These come with features 7 and 8, or never.
- Tools in blind compare (both sides must get the same thing), titles, About-you suggestions or condensing.
- Sending earlier tool calls back to the model in later turns. History keeps only the reply text.
- Per-tool switches.

## Anti-goals

- Any tool that reaches the network or changes a file.
- `read_folder_file` reading anything outside the project's indexed files: no `..`, absolute paths, hidden files, or files the index skipped.
- A model without tool support getting a tools field it can't handle (the request fails or the model writes junk).
- Tools eating a laptop's 4096-token context. Definitions are only sent when the setting is on and the model supports them, and the folder tools only on folder pages.

## Spike (2026-12-18, bundled llama-server b12329, Qwen3.5-4B Q4_K_M, `--jinja`)

- `/props` → `chat_template_caps.supports_tool_calls: true` (and `supports_tools`, `supports_parallel_tool_calls`).
- Streaming: `delta.tool_calls[{index, id, type, function:{name, arguments}}]`. `id` and `name` come in the first piece, `arguments` arrives in pieces to concatenate, and the last chunk has `finish_reason: "tool_calls"`. The content can be empty or null.
- Round 2, with `{"role":"assistant","content":null,"tool_calls":[...]}` plus `{"role":"tool","tool_call_id":id,"content":"35800.5"}`, answered "The result of 1234.5 * 87 / 3 is 35800.5."
- No misfires: "hi", a haiku and photosynthesis got plain answers. "What day is it today?" called `current_time`.
- Cost: two tool definitions added 302 prompt tokens (via `/apply-template` with `tools`).

## Approaches considered

1. **Loop in the chat service, engine stays one request (chosen).** The engine parses tool-call deltas into a new `StreamEvent::ToolCalls` and ends the stream. `run_reply` runs the tools and calls `engine.stream` again. The tools need the store and the project, which only the service has. The engine stays a dumb streamer, and local and remote engines get tools for free through the shared wire.
2. Loop inside the engine (`wire::stream_reply`). The engine would need store and project access, and condense/titles/compare would have to opt out. Rejected: wrong owner.
3. Prompt-only tools: describe them in the system prompt and parse text such as `<tool>…</tool>`. No server support needed, but it is fragile on small models and duplicates what `--jinja` already does. Rejected.

## Design

### Wire (engine)

- `ChatMessage` gains wire-only tool turns. An assistant message can carry `tool_calls: Vec<ToolCall {id, name, arguments}>`, and a message can be a tool result (`tool_call_id: Some(id)`, sent as role `"tool"`). The store's `Role` enum is not changed; tool turns are never stored as messages.
- `ChatRequest.tools: Option<serde_json::Value>`: the OpenAI `tools` array, sent only when `Some`.
- `ReplyState` collects `delta.tool_calls` by index and emits `StreamEvent::ToolCalls(Vec<ToolCall>)` before `Done`. If a call's arguments are not valid JSON, it is still passed on, and the tool reports the error to the model.
- `Engine::uses_tools() -> bool` (async, default false). The local engine reads `/props` `chat_template_caps.supports_tool_calls` once and caches it. The remote engine reads it in the `/props` call it already makes. The router forwards it, and FakeEngine has a setter.

### Tools module (`src-tauri/src/tools/`)

- `calc`: our own small parser over f64. It handles `+ - * / % ^`, parentheses, unary minus, `sqrt abs round floor ceil ln log exp sin cos tan`, and `pi e`. Input is capped at 500 characters. Errors are plain ("Division by zero"). Output has up to 12 significant digits, and whole numbers print without ".0". We wrote our own because `evalexpr` does integer division on integers ("7/2" = 3).
- `time`: `chrono` (clock feature), e.g. "Thursday, 18 December 2026, 14:05 (UTC-05:00)". New dependency: the standard library has no local timezone.
- `folder`: `list` returns the project's `project_files` rows with status 'ok' (relative paths, at most 200). `read` accepts a path only if it exactly matches an 'ok' row. It then joins it to the project root, canonicalizes, checks the result is still under the canonical root, extracts with `attachments::extract`, and cuts to `excerpt_budget_chars(context)` with "[…the file continues]".
- `ToolSet::for_page(project_has_folder) -> definitions JSON`. `run(store, project, context, call) -> ToolUse {name, label, output, ok}`. An unknown tool or bad arguments return `ok:false` with a plain error. That goes back to the model and never ends the reply. File reads run in `spawn_blocking`.

### Chat service loop (`run_reply`)

- Tools are used when the setting is on (`tools_enabled`, default true), `engine.uses_tools()`, and the request is a page reply. `prepare` counts the tool definitions as `count_tokens(definitions JSON) + 200` (template preamble; deliberately over, never under). That is added to `new_tokens` for the memory check and to the prompt tokens for `max_tokens`.
- Each round streams as today (tokens and thinking go to the UI and are saved). On `ToolCalls`, for each call: run the tool, emit `StreamKind::Tool` (text = JSON `ToolUse`), and append it to the reply's tool uses. Then append the assistant turn (that round's content plus the calls) and the tool results to the request messages. Re-count with `count_chat_tokens` plus the definitions overhead, recompute `max_tokens`, and stream again.
- Thinking (if on) applies to round 1 only.
- Round 5 is sent without `tools`, so the model has to answer.
- Stop: the cancel token is checked before each tool and before each round. Stopped keeps what was written.
- Out of room (a round would get fewer than 64 tokens): end the reply with the plain error "This page ran out of memory while using tools. Start a new page." Any partial text is kept as interrupted.
- Reply text is the concatenation of every round's content. Tool uses are saved on the assistant message (migration 012: `messages.tool_uses TEXT`, a JSON array, null when none), with each output cut to 2,000 characters for storage. `get_thread` returns them.

### UI

- A tool-use list in `Message.tsx`, between the thinking block and the reply, styled like the thinking disclosure. A small label "Used N tool(s)" expands to one line per use (`label`), and each line expands to its `output` in a muted mono block. A failed use shows its error in the same muted style, with no alarm colour. Live: `tool` stream events append while the reply streams.
- Settings: a "Tools" section with the switch "Let the model use tools" and the hint "Calculator, date and time, and on project pages your folder's files. Everything runs on this computer."

## Left to the builder

Exact wording of labels, the CSS values (reuse the thinking block's tokens), and test names.
