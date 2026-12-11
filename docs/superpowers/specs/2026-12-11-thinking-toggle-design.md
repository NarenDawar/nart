# Thinking toggle: design

Date: 2026-12-11. Size: small change. First of the post-1.0 feature run (thinking, small items, memory, files, images, tools, MCP, web search, voice, canvas, then release).

## Intent

Let a person ask the model to think before a hard question, the way ChatGPT's "Think" button does, without making every reply slow. Nart is aimed at laptops: it must work at a 2048-token context and do better with more.

## Goals

- A **Think** toggle in the composer, next to Send. It applies to the **next message only** and switches itself off after sending (owner's decision).
- A thought reply shows a collapsed line above the answer, "Thought for 12 s", that expands to the thinking text.
- The model always gets to answer: thinking is capped so it cannot use up the whole reply.

## Non-goals

- No "always think" setting per page or preset.
- No thinking for titles, summaries, calibration or Compare. Those keep `enable_thinking: false`.
- The edit box (editing a sent message) gets no toggle in this round.

## Anti-goals

- A reply that is all thinking and no answer.
- Old thinking sent back to the model on later turns (wastes memory; Qwen's guidance is to drop it).

## Approaches

1. **Engine-side budget per request (chosen).** llama-server b12329 accepts `thinking_budget_tokens` in the chat request; when the budget runs out it closes the thinking and the model answers, in one request. Verified live on 2026-12-11: no budget gave 600 tokens of thinking and no answer; a budget of 60 gave a short think and then an answer.
2. Nart counts thinking tokens, stops the reply and asks again with "now answer": two requests and fiddly edge cases for what the engine already does.
3. No budget, larger reply limit: fails on laptops (the test above).

## Design

**Request.** `ChatRequest` gets `think: bool`. When true, `chat_body` sends `chat_template_kwargs.enable_thinking: true` and `thinking_budget_tokens: B`; when false, it is unchanged.

**Budget.** With Think on, the reply limit is raised from a quarter of the context to half: `max_tokens = min(context / 2, context - prompt_tokens)`, never below the normal limit, then capped by the preset's `max_tokens` as today. `B` is 60% of that `max_tokens`. At 2048: about 1024 for the reply, about 614 of it for thinking.

**Streaming.** `StreamEvent` gets `Thinking(String)`. `ReplyState::handle` emits it for `delta.reasoning_content` (it currently drops it). The stall watch already counts reasoning as activity; no change there. The UI shows thinking text live while it streams, collapsed by default.

**Storage.** Migration `005`: `messages.reasoning TEXT NULL` and `messages.thought_ms INTEGER NULL` (time from the first thinking token to the first answer token). Saved with the reply, including partial thinking when a reply is stopped or fails.

**What the model sees later.** `prompt::assemble` never includes `reasoning`. Condensing summaries and title requests use `content` only.

**Write again.** Regenerating a reply repeats its choice: if the reply being replaced thought, the new one thinks too.

**Which models.** Catalog entries get `thinks: bool` (true for the Qwen3.5 family, false for Phi-4). The toggle is hidden for models marked false; for models from Hugging Face search (unknown), it is shown, and a model that ignores `enable_thinking` just answers.

**Remote engine.** The Kaggle notebook pins llama.cpp b13083, newer than the sidecar's b12329. The budget field should work there; the builder checks the notebook's server help or a live call if possible. If the remote ignores it, thinking there is simply uncapped. No code branches on this.

**Export.** Markdown export puts a reply's thinking in a quoted block headed "Thinking" above the answer.

**Accessibility.** The toggle is a real toggle button (`aria-pressed`). The collapsed line is a disclosure button (`aria-expanded`). Thinking text is not announced live; only the answer is, as today.

## Left to the builder

- Exact wording of strings, the icon, and the styling, matching the existing composer (use the impeccable skill's guidance, no AI tells).
- Test placement, following the existing Rust and Vitest patterns.

## Calls made by Claude (owner to check)

- 60% of the reply for thinking; half the context for a thought reply.
- Thinking stored but never re-sent; included in exports.
- Write again repeats the thinking choice; the edit box has no toggle yet.
- Toggle hidden only for catalog models known not to think.
