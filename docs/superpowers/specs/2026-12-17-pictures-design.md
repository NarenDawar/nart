# Feature 5: Pictures (vision)

Status: owner said "just dive in" (2026-12-17), so the calls below are the builder's. The owner may override any of them.

## Intent

You can give Nart a picture and ask the model on your own computer about it: a screenshot of an error, a photo of a receipt, a diagram. Like everything else in Nart, the picture never leaves the computer.

## Goals

- Attach pictures in three ways: the paperclip, dragging a file onto the page, and pasting (Ctrl+V, for example a screenshot).
- The Qwen3.5 models in the catalog (0.8B, 2B, 4B, 9B, 27B) can see pictures. Each needs a second file, its "picture add-on" (llama.cpp's `mmproj`). Nart downloads the add-on the first time someone attaches a picture with that model, after the person agrees.
- Pictures are stored in the encrypted database with their message, so the page reloads, retries and edits the same way as with text files.
- The context meter, the "too big" check and condensing all count picture tokens.

## Non-goals (v1)

- Hugging Face models added from the library search. Their add-on files are still hidden, and such models are treated as unable to see.
- The remote (Kaggle) engine and blind compare: no pictures.
- Generating or editing pictures.
- Pictures from the project folder (feature 4) in search.

## Anti-goals

- Sending a picture anywhere off the computer.
- A picture that silently does nothing. If the model can't see it, the person is told before sending, and sending is blocked.
- A large photo that fills the whole context on a 4096-token laptop.

## What we measured (spike, 2026-12-17)

These numbers come from the bundled llama-server b12329, Qwen3.5-0.8B Q4_K_M with `mmproj-F16.gguf`, on a Ryzen 7730U.

- It works with OpenAI-style content parts: `{"type":"image_url","image_url":{"url":"data:image/png;base64,..."}}`.
- A picture costs about 1 token per 32×32-pixel block:
  - 1600×900 cost 1,429 prompt tokens and took 23 s. The model read "Invoice #4417", "$312.50" and "red square" correctly.
  - 400×225 cost 113 tokens (including the question) and took 3 s.
- The server has `--image-max-tokens N`, which caps the tokens any one picture can use.

## Approaches considered

1. **Picked: Nart shrinks the picture itself, then sends it as a data URL to llama-server with `--mmproj`.** Before storing, Rust decodes the picture, scales it down so it has at most 1024×1024 pixels in area, and re-encodes it as JPEG. The token cost is then known in advance (≤ ~1,030) and matches what the server does.
2. **Send the original and let the server cap it with `--image-max-tokens` alone.** Simpler, but it stores 20 MB originals in the database and the token count is unknown until the server reports it.
3. **Turn pictures into text with a separate OCR step.** It works with every model, but loses everything that isn't text (charts, layouts, photos), and adds an OCR engine.

## Design

### Picture add-on (projector)

- Each Qwen entry in `catalog/models.json` gets a `projector` object:
  - `{ file, url, sha256, size_bytes }`, pinned to the same revision as the model.
  - It uses `mmproj-F16.gguf`. The checksums were taken on 2026-12-17:

    | Model | Size (bytes) | sha256 |
    |---|---|---|
    | 0.8B | 204,987,232 | 56e4c6cf… |
    | 2B | 668,227,264 | 7035e9cb… |
    | 4B | 672,423,616 | cd88edcf… |
    | 9B | 918,166,080 | f70dc350… |
    | 27B | 927,607,040 | 458bc46d… |

    The full values are in the plan.
  - Phi-4 has none.
- The add-on sits beside its model file as `<model file stem>.mmproj-F16.gguf`, found by name (no database column), so moving the models folder and deleting a model handle it like the model itself.
- A model **can see** when its catalog entry has a projector. Its add-on is **ready** when `projector_path` points at a file that exists.
- Downloading the add-on:
  - It uses the same path as model downloads (`download_file`, `Purpose::ModelDownload`, sha256 check, `.part` file, cancel). The network badge shows it.
  - It is saved in the models folder as `<model file stem>.mmproj-F16.gguf`, so two models' add-ons never collide.
- Deleting a model deletes its add-on too.
- Launching:
  - `LaunchSpec` gets `projector: Option<PathBuf>`.
  - `LoadKey` gets `vision: bool`, so a model whose add-on has just arrived is reloaded on the next send.
  - `server_args` adds `--mmproj <path> --image-max-tokens 1024` for chat servers only.

### Reading a picture

- There is a new `chat/images.rs`:
  - It accepts png, jpg/jpeg, webp, gif (first frame) and bmp.
  - It recognises a picture by its content (magic bytes), not by its name.
  - It keeps the existing 20 MiB file cap.
  - It refuses a picture over 12,000 px on either side, via the `image` crate's decode limits (this guards against decompression bombs).
- Processing:
  - Flatten any transparency onto white.
  - Scale down (Lanczos3, keeping the aspect ratio) so that width × height ≤ 1,048,576.
  - Never scale up.
  - Encode as JPEG, quality 88.
  - Also make a thumbnail at most 160 px on the long side, JPEG quality 80.
- Token estimate: `ceil(w/32) * ceil(h/32) + 4`. The plan includes a live check against the server's own count. If the formula is off, the builder fixes the constant, not the design.
- New dependency: the `image` crate with only the png, jpeg, webp, gif and bmp features.

### Storage

- Migration 011 adds `attachments.image BLOB NULL` (the processed JPEG) and `attachments.image_tokens INTEGER NULL`.
- For a picture, `extracted_text` is `''`.
- Thumbnails are not stored. They are made again from `image` when needed, since they're cheap at this size.
- Pending pictures are held in `PendingAttachments` the same way as text files, with the processed bytes in memory until the message is sent.

### Into the prompt

- `ChatMessage` gets `images: Vec<String>` (base64 JPEG, default empty).
- `messages_json` writes a message with no pictures exactly as today, as a plain string. A message with pictures is written as a parts array: the pictures in attach order, then the text.
- `prompt::assemble` fills `images` from that message's picture attachments. Text attachments keep their file blocks.
- Pictures are sent again on every turn while their message is in the active (not condensed) part of the page. llama-server's prompt cache makes that cheap.
- Condensing:
  - When a message with pictures is folded into a summary, each picture becomes the text `[picture: <name>]` in the transcript the summary is written from. The summary model never sees the pixels.
- Token counting:
  - The existing `/apply-template` + `/tokenize` count runs on the messages with pictures removed. The pictures' `image_tokens` are then added.
  - This happens in the same places that count file tokens today: `pending_input_tokens`, page room, and the send path.
  - A picture's tokens count toward `judge()`'s "too big" in the UI exactly like a text file's.

### When the model can't see

`attach_file` / `attach_image_bytes` return an `AttachmentInfo` with a new `picture` field:

```
picture: null | {
  thumb: string,      // data URL of the thumbnail
  width, height,
  vision: "ready" | "needs_addon" | "unable",
  addon_bytes: number | null,
}
```

- `ready`: a normal chip with a thumbnail.
- `needs_addon`:
  - The chip shows the thumbnail, then: "To see pictures, Qwen3.5 4B needs a 670 MB add-on." with a **Download** button.
  - The download shows progress on the chip. Once it is done, the chip becomes ready.
  - Send is blocked until then.
- `unable`:
  - The chip says "Phi-4 can't see pictures. Pick a Qwen model to send this."
  - It does the same with the remote engine: "Pictures work with models on this computer."
  - Send is blocked.
- `vision` is worked out again when the page's model changes, so chips update without re-attaching. The UI asks for a new `picture_status(conversation_id)`, called whenever the model or engine changes.

### UI

- Paperclip:
  - The picker filter becomes "Files and pictures": the text and PDF extensions plus png, jpg, jpeg, webp, gif and bmp.
  - Drag-and-drop already passes paths, and the backend now routes pictures.
- Paste:
  - The composer's `onPaste` reads `clipboardData.files` that are images.
  - Each is sent as bytes to a new `attach_image_bytes(bytes, name, conversation_id, leaf_id)` command, named "Pasted picture.png".
  - Pasted text behaves as today.
- Sent messages:
  - Pictures show as thumbnails above the text, not as file names.
  - Clicking one opens it larger in a simple dialog (Escape closes it), loaded with a new `attachment_image(id) -> data URL`.
- Library card: a Qwen model shows "Sees pictures". Once the add-on is downloaded, the card's size line includes it.
- A message can be sent with pictures and no text.
- Export and print:
  - Markdown and JSON export write `[picture: name]`.
  - Print shows the thumbnails, because they're in the page.
- Every new string follows the existing plain-voice copy, and the UI follows `impeccable` guidance.

## Left to the builder

- Exact CSS for chips and thumbnails, within the existing tokens.
- Where `picture_status` is triggered in the React tree.
- The unit tests. Each Rust module and each React change gets tests in the style already used.
- Calibrating the token-estimate constant in the live check.
