# Thinking Toggle Implementation Plan

> **For agentic workers:** Executed with the opencode-delegate skill: Claude orchestrates and reviews, DeepSeek (OpenCode Go) implements Tasks 1, 3, 4 and 5 from one-page specs in `.oc-tasks/`. Task 2 (migration) is Claude's. Steps use checkbox (`- [ ]`) syntax.

**Goal:** A per-message Think toggle: the model thinks within a token budget, the thinking is shown collapsed above the answer, saved, and never sent back to the model.

**Architecture:** `ChatRequest.thinking_budget: Option<u32>` turns thinking on per request; the engine (`thinking_budget_tokens`) ends thinking at the budget. `ReplyState` turns `reasoning_content` into `StreamEvent::Thinking`; `run_reply` streams it as `StreamKind::Thinking` and saves it in new `messages.reasoning` / `messages.thought_ms` columns. The composer sends `think` with the next message only.

**Tech Stack:** Rust (Tauri 2, rusqlite/SQLCipher, tauri-specta), React 19 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-12-11-thinking-toggle-design.md`

## Global Constraints

- Thinking applies to the next message only; the toggle switches off after a send.
- Thought reply limit: `min(context / 2, context - prompt_tokens)`, never below the normal `reply_max_tokens`, then capped by the preset's `max_tokens`. Thinking budget: 60% of that final `max_tokens` (`max_tokens * 6 / 10`).
- Request fields when thinking: `chat_template_kwargs.enable_thinking: true` and `thinking_budget_tokens: <budget>`. Otherwise the body is unchanged (`enable_thinking: false`, no budget field).
- Titles, summaries, calibration and Compare never think.
- `reasoning` is never sent to the model: not in `prompt::assemble`, not in condense transcripts, not in title requests.
- No new dependencies. User-facing copy is plain sentences, no AI tells.
- Rust: `cargo test --lib` and `cargo clippy --lib -- -D warnings` clean. Front end: `pnpm test`, `pnpm typecheck`, `pnpm lint` clean.
- `src/ipc/bindings.ts` regenerated with `UPDATE_BINDINGS=1 cargo test bindings_are_current` (in `src-tauri`) whenever a command or IPC type changes.

## Review Focus

1. Stop pressed while the model is still thinking: the reply has thinking but no answer. Expect status `Stopped`, reasoning saved, and the empty answer never sent to the model later. Test in Task 3.
2. The engine errors mid-thinking: expect status `Error` (no answer text), reasoning saved, error shown. Test in Task 3.
3. A model that ignores `enable_thinking` (no `reasoning_content` at all): expect a normal reply, `reasoning` NULL, no "Thought for" line. Tests in Tasks 3 and 5.
4. Write again on a thought reply on a page now past half its context: the limit falls back to `reply_max_tokens` and the budget shrinks with it; never 0. Test in Task 3.
5. Thinking split across many SSE chunks, interleaved with progress events: all of it is kept in order. Test in Task 1.

---

### Task 1: Engine — thinking budget in the request, thinking events out (DeepSeek)

**Files:**
- Modify: `src-tauri/src/engine/mod.rs` (`ChatRequest`, `StreamEvent`)
- Modify: `src-tauri/src/engine/wire.rs` (`chat_body`, `ReplyState::handle`, tests)
- Modify: every other `ChatRequest { .. }` literal (19 total; find with `rg "ChatRequest \{" src-tauri/src`): add `thinking_budget: None`.
- Modify: any exhaustive `match` on `StreamEvent` outside `chat/service.rs` (e.g. `chat/memory.rs`, `chat/titles.rs`, `engine/calibrate.rs`, `compare/run.rs`, `engine/fake.rs`): ignore `Thinking`.

**Interfaces:**
- Produces: `ChatRequest.thinking_budget: Option<u32>` (None = thinking off); `StreamEvent::Thinking(String)`.

- [ ] **Step 1: Write failing tests in `wire.rs` tests**

```rust
#[test]
fn chat_body_turns_thinking_on_with_a_budget() {
    let b = chat_body(&ChatRequest { thinking_budget: Some(300), ..req() });
    assert_eq!(b["chat_template_kwargs"]["enable_thinking"], true);
    assert_eq!(b["thinking_budget_tokens"], 300);
    let off = chat_body(&req());
    assert_eq!(off["chat_template_kwargs"]["enable_thinking"], false);
    assert!(off.get("thinking_budget_tokens").is_none());
}

#[test]
fn reasoning_becomes_thinking_events_in_order() {
    let s = format!(
        "data: {}\n\ndata: {}\n\ndata: {}\n\n{}data: [DONE]\n\n",
        json!({"choices":[{"delta":{"reasoning_content":"Let me "}}]}),
        json!({"choices":[],"prompt_progress":{"total":10,"cache":0,"processed":10,"time_ms":1}}),
        json!({"choices":[{"delta":{"reasoning_content":"think."}}]}),
        chunk("Answer"),
    );
    let ev = run(&[s.as_bytes()]);
    assert_eq!(ev[0], StreamEvent::Thinking("Let me ".into()));
    assert_eq!(ev[1], StreamEvent::Thinking("think.".into()));
    assert_eq!(ev[2], StreamEvent::Token("Answer".into()));
}
```

Replace the existing `reasoning_and_progress_chunks_are_ignored` test: progress chunks are still ignored, reasoning is not. Update `req()` in the wire and llama test modules with `thinking_budget: None`.

- [ ] **Step 2: Run** `cargo test --lib engine::` — expect compile failure (no field / variant).
- [ ] **Step 3: Implement.** Add the field and variant. `chat_body`: when `Some(b)`, set `enable_thinking: true` and `thinking_budget_tokens: b`. `ReplyState::handle`: a non-empty `delta.reasoning_content` pushes `StreamEvent::Thinking(text)` before any `content` in the same chunk; it does not count toward `tokens_seen`. Add `thinking_budget: None` to every other literal; add a `StreamEvent::Thinking(_) => {}` arm wherever a match is exhaustive.
- [ ] **Step 4: Run** `cargo test --lib` and `cargo clippy --lib -- -D warnings` — expect PASS.
- [ ] **Step 5: Commit** `feat(engine): thinking budget per request and thinking events`.

### Task 2: Storage — reasoning on messages (Claude)

**Files:**
- Create: `src-tauri/src/store/migrations/005_reasoning.sql`
- Modify: `src-tauri/src/store/mod.rs` (register migration), `src-tauri/src/store/conversations.rs` (`Message`, `MESSAGE_COLS`, `message_from_row`, new fn)

**Interfaces:**
- Produces: `Message.reasoning: Option<String>`, `Message.thought_ms: Option<i64>` (serialized camelCase to the webview); `pub fn update_message_reasoning(store: &Store, id: MessageId, reasoning: &str, thought_ms: Option<i64>) -> Result<()>` (empty `reasoning` stores NULL).

- [ ] **Step 1: Failing test** in `conversations.rs` tests: insert an assistant message, `update_message_reasoning(&s, id, "hmm", Some(1200))`, `get_message` returns `reasoning == Some("hmm")`, `thought_ms == Some(1200)`; a second call with `""` gives `None`. A fresh message has both `None`.
- [ ] **Step 2: Run** `cargo test --lib store::` — expect FAIL.
- [ ] **Step 3: Implement.** SQL: `ALTER TABLE messages ADD COLUMN reasoning TEXT; ALTER TABLE messages ADD COLUMN thought_ms INTEGER;` Append both columns to `MESSAGE_COLS` and read them in `message_from_row`. Check the migration test that counts migrations, and the FTS triggers (reasoning is not indexed for search).
- [ ] **Step 4: Run** `cargo test --lib`; regenerate bindings — expect PASS.
- [ ] **Step 5: Commit** `feat(store): keep a reply's thinking and how long it took`.

### Task 3: Service — think on send, budget, save and stream thinking (DeepSeek)

**Files:**
- Modify: `src-tauri/src/chat/service.rs` (`StreamKind`, `Ask`, `prepare`, `send_message`, `regenerate`, `run_reply`, new fns)
- Modify: `src-tauri/src/commands/chat.rs` (`send_message` command gets `think: bool`; tests' `send` helper passes `false`)
- Modify: `src/ipc/bindings.ts` (regenerated)

**Interfaces:**
- Consumes: Task 1 field and variant; Task 2 `update_message_reasoning`, `Message.reasoning`.
- Produces: `StreamKind::Thinking` (serialized `"thinking"`, `text` = next piece of thinking); command `send_message(conversation_id, parent_id, text, attachment_ids, think: bool)`; `pub fn thought_reply_max_tokens(context: u32, prompt_tokens: u32) -> u32`; `pub fn thinking_budget(max_tokens: u32) -> u32`.

- [ ] **Step 1: Failing tests** (in `service.rs` and `commands/chat.rs` tests, using the existing fake engine and `push_script`):
  - `thought_reply_max_tokens(2048, 100) == 1024`; `thought_reply_max_tokens(2048, 1500) == 548` (the room left; the normal limit there is 512); `thought_reply_max_tokens(2048, 2040) == reply_max_tokens(2048, 2040)`. `thinking_budget(1024) == 614`; `thinking_budget(16) == 9`.
  - Sending with `think: true` puts `thinking_budget: Some(thinking_budget(max_tokens))` in the engine request; `think: false` puts `None`. Edit and the new-page path follow the same flag; `edit_message` always sends `false`.
  - Script `[Thinking("a"), Thinking("b"), Token("Hi"), Done]`: emits `thinking` events "a","b" before the token; saved message has `reasoning == Some("ab")`, `thought_ms.is_some()`, `content == "Hi"`.
  - Review Focus 1: script `[Thinking("a")]` then stop: status `Stopped`, `reasoning == Some("a")`, `content == ""`, and the next send's assembled prompt does not contain it.
  - Review Focus 2: script `[Thinking("a"), Error("gone")]`: status `Error`, `reasoning == Some("a")`.
  - Review Focus 3: script without `Thinking` and `think: true`: `reasoning == None`.
  - Review Focus 4: regenerate on a reply whose `reasoning` is `Some` sends `thinking_budget: Some(_)` with a nonzero value; on a reply without reasoning sends `None`.
  - `prompt::assemble` output for a path whose assistant has `reasoning` contains only `content`.
- [ ] **Step 2: Run** `cargo test --lib chat:: commands::` — expect FAIL.
- [ ] **Step 3: Implement.** `thought_reply_max_tokens = max(reply_max_tokens(c,p), min(c/2, c.saturating_sub(p)))`. `thinking_budget = max_tokens * 6 / 10`. `Ask::New` gets `think: bool`; `Ask::Again` thinks when the replaced reply's `reasoning.is_some()` (pass it from `regenerate`). In `prepare`, use `thought_reply_max_tokens` when thinking, apply the preset cap as today, then set `thinking_budget`. In `run_reply`, accumulate `Thinking` text, emit `StreamKind::Thinking`, note the instant of the first thinking piece and of the first answer token; at every save point (`FLUSH_EVERY` and the final save) also call `update_message_reasoning` when any thinking arrived, with `thought_ms` = first token − first thinking (or now − first thinking when no answer came). Regenerate bindings.
- [ ] **Step 4: Run** `cargo test --lib`, `cargo clippy --lib -- -D warnings` — expect PASS.
- [ ] **Step 5: Commit** `feat(chat): think on request, within a budget, and save the thinking`.

### Task 4: Catalog flag, page model flag, export (DeepSeek)

**Files:**
- Modify: `catalog/models.json` (`"thinks": true` for the four Qwen3.5 entries, `false` for Phi-4), `src-tauri/src/catalog.rs` (`CatalogModel.thinks: bool`, `#[serde(default = "yes")]` so missing means true)
- Modify: `src-tauri/src/engine/router.rs` (`PageModel.thinks: bool`: the catalog entry's flag; true for Hugging Face and unknown models and for remote pages)
- Modify: `src-tauri/src/chat/export.rs` (`export_markdown`)
- Modify: `src/ipc/bindings.ts` (regenerated)

**Interfaces:**
- Produces: `PageModel.thinks: bool`.

- [ ] **Step 1: Failing tests:** catalog test: every Qwen3.5 entry `thinks`, Phi-4 does not. Router test: `page_model` for a page on Phi-4 has `thinks == false`, on Qwen3.5 4B `true`. Export test: an assistant message with `reasoning == Some("step one\nstep two")` renders, before its answer, exactly:

```
> **Thinking**
>
> step one
> step two
```

  followed by a blank line; a message without reasoning renders as today.
- [ ] **Step 2: Run** `cargo test --lib` — expect FAIL.
- [ ] **Step 3: Implement** the field, flag lookup and export block. Regenerate bindings.
- [ ] **Step 4: Run** `cargo test --lib`, clippy — expect PASS.
- [ ] **Step 5: Commit** `feat: mark which models think; export thinking`.

### Task 5: Front end — Think toggle and the thinking disclosure (DeepSeek)

**Files:**
- Modify: `src/features/chat/Composer.tsx` (+ `Composer.test.tsx`)
- Modify: `src/features/chat/useChatStream.ts` (`LiveReply.thinking`, `"thinking"` events, `send` passes `think`)
- Modify: `src/features/chat/ChatView.tsx` (holds the toggle state, passes `thinks` from the page model)
- Modify: `src/features/chat/Message.tsx` (+ `Message.test.tsx`), `src/features/chat/chat.css`
- Modify: `src/dev/mockTauri.ts` (mock `send_message` accepts `think`; add a scene with a thought reply)

**Interfaces:**
- Consumes: command `send_message(..., think)`, `StreamKind` `"thinking"`, `Message.reasoning`, `Message.thoughtMs`, `PageModel.thinks`.
- Produces: `ComposerProps.think: boolean`, `ComposerProps.onThinkChange: (on: boolean) => void`, `ComposerProps.canThink: boolean`.

- [ ] **Step 1: Failing tests:**
  - Composer: with `canThink`, a button named "Think" with `aria-pressed="false"`; clicking calls `onThinkChange(true)`. With `canThink={false}` there is no such button.
  - ChatView: after sending with Think on, `sendMessage` was called with `think: true` and the Think button is `aria-pressed="false"` again; the next send passes `false`.
  - Message: a reply with `reasoning: "abc", thoughtMs: 12000` shows a button "Thought for 12 s" with `aria-expanded="false"`; clicking shows "abc". A reply without reasoning shows no such button. While streaming with thinking and no answer yet, the button reads "Thinking".
- [ ] **Step 2: Run** `pnpm test` — expect FAIL.
- [ ] **Step 3: Implement.** Think button sits left of Send, a real `<button aria-pressed>`; hidden when `!canThink`; new pages (no page model yet) show it. `LiveReply.thinking` accumulates `"thinking"` text the same way `text` accumulates tokens. Disclosure: collapsed by default, thinking in a muted, smaller style; durations under 1 s read "Thought for 1 s"; whole seconds, rounded. Thinking is not in the live region. Match the existing composer and message styling.
- [ ] **Step 4: Run** `pnpm test`, `pnpm typecheck`, `pnpm lint` — expect PASS.
- [ ] **Step 5: Commit** `feat(ui): Think toggle and thinking disclosure`.

### Task 6: Live check (Claude)

- [ ] Rebuild the installer, install, and on the real app: send with Think on (thinking streams, answer appears, toggle resets), Stop during thinking, Write again on a thought reply, export a page, and a page on Qwen3.5 0.8B at 2048 context. Fix anything found before release notes.
