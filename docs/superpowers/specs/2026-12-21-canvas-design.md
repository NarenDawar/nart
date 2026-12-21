# Canvas: one working document beside the chat

Date: 2026-12-21. Size: project. Tenth item of the post-1.0 run (thinking, small items, memory, files, pictures, tools, MCP, web search, voice, **canvas**, release). The owner approved the shape below ("Go"); implementation details marked "(call)" are Claude's.

## Intent

When you iterate on one piece of work (a function, an email, an essay), the latest version gets buried in the chat. A canvas keeps one current version in a panel beside the conversation: you edit it directly, and the model rewrites it when you ask.

## Goals

- "Open in canvas" on every code block and on every assistant reply.
- A right-hand panel with an editable document, Undo, Copy, Save as…, Close.
- One canvas per conversation, saved in the database.
- While the canvas is open, the next message carries the document; a reply that rewrites it is put into the panel, and the chat shows a short "Updated the canvas" line instead of the full text.

## Non-goals

- The model opening or editing the canvas on its own (tool calling is unreliable on the small models most users run, and is off when tools are off).
- Several canvases per conversation, diffs, syntax-highlighted editing, live collaboration.

## Anti-goals

- A reply that only answers a question about the document must not wipe the document.
- The canvas must never make a message silently bigger than the model's memory.

## Approaches considered

1. **User-driven canvas (picked).** The user opens the panel; while open, the document travels with each message and the reply's rewritten document is put back. Works with every model, tools on or off.
2. **Model-driven canvas through a `write_canvas` tool** (ChatGPT style). Needs tool calling, which small local models do badly; dropped.
3. **Canvas as a plain "pinned message".** No editing, no round trip; too little over today's copy button.

## Design

### How the document travels (call)

The canvas is sent as a **text attachment** of the message, named `Canvas: <title>` (a colon can't appear in a Windows file name, so no real file collides). This reuses the attachment path end to end: it is saved with the message, counted by the memory check, condensed like any file, and resent unchanged on Regenerate. The model sees it as `<file name="Canvas: …">`.

When the message being answered carries a canvas attachment, one line is added to the system prompt (like the web-search line): reply with the complete updated document in one fenced code block when asked for a change; answer normally otherwise.

### Putting the reply back (call)

When such a reply completes, the backend takes the **longest closed fenced block** in it. It replaces the canvas only if the canvas is empty or the block is at least 40% of the canvas's length; this keeps a short snippet in an answer from replacing the whole document. The old text becomes the Undo text, and the reply is recorded as a canvas reply. A `canvas` stream event follows `done`, so the panel reloads.

### Size (call, changes the approved wording)

The approved design said "warn above half the context". Using the attachment path gives a better rule for free: the canvas is judged exactly like an attached file. If it can't fit in one message even after condensing, sending is refused with "The canvas is too big for this model's memory. Shorten it, or close the canvas to send without it."

### Storage

Migration 014: `canvases` (one row per conversation: title, lang, content, previous, open, updated_at; removed with the conversation) and `canvas_replies` (ids of replies that updated a canvas; removed with the message). Undo swaps `content` and `previous`, so pressing it twice redoes.

### Interface

- Code block bar: "Open in canvas" next to "Copy code". Title "<lang> code" or "Code".
- Assistant reply actions: "Open in canvas". Title = first line of the reply, without markdown marks, up to 60 characters, or "Reply".
- Opening again over an existing canvas replaces it; Undo brings the old one back.
- Panel: title, Undo, Copy, Save as…, Close; a textarea (monospace when the document came from a code block). Edits save after 500 ms of quiet.
- Above the composer while open: "Canvas "<title>" is sent with your next message."
- A canvas reply shows "Updated the canvas" with "Open canvas" and "Show reply".
- Layout: the panel takes about 38% of the chat width (at least 20rem). Below 900 px it covers the chat.

## Left to the builder

CSS details within the existing tokens, test structure, and the exact debounce code.

## Live check (2026-12-21, debug build, Qwen3.5 4B)

- Code block → Open in canvas: panel opened with the code, monospace, note above the composer.
- "Add a docstring and type hints": canvas replaced with the rewritten function, chat shows "Updated the canvas"; Undo restored the old code and a second Undo redid.
- "What does % do here?" with the canvas attached: plain answer, canvas unchanged.
- Found and fixed live: the code bar button was centered and in the body font; the composer shrank to ~116 px beside the panel (now wraps to two rows under 36rem); code wrapped in the editor (now scrolls sideways). Panel narrowed to 38%.
- Not checked live: Save as… (native picker), the under-900 px overlay, the too-big refusal (unit-tested).
