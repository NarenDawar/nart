# Projects and chatting with a folder: design

Date: 2026-12-12. Fourth round of the post-1.0 feature run. Also carries per-project instructions (moved here from round 2).

## Intent

Like Claude or ChatGPT Projects, but nothing leaves the PC: a project has a name, instructions, one folder and its pages. Nart indexes the folder and puts the parts that matter into each question.

## Owner's decisions

- Hybrid search: keywords (SQLite FTS5, already in the app) plus meaning (local embeddings).
- Embedding model: **Qwen3-Embedding 0.6B Q8_0**, official `Qwen/Qwen3-Embedding-0.6B-GGUF`, Apache-2.0, 639,150,592 bytes, sha256 `06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439`, 1024 dimensions, 100+ languages.
- One folder per project.

## Projects

- Table `projects(id, name, instructions, folder NULL, created_at)`; `conversations.project_id NULL`. Name ≤ 60 chars, instructions ≤ 2,000 chars.
- System prompt order: preset prompt, then `Instructions for this project:\n…` when set, then About you.
- Sidebar: a **Projects** group above the page list; each project expands to its pages. Pages in a project are not repeated in the dated list. "New project" button.
- Clicking a project opens the **project view** in the middle: name (editable), instructions, folder and its index state, the project's pages, and **New page in this project**.
- A page's menu gets **Move to project** (and **Remove from project**).
- Deleting a project keeps its pages: they move out of the project (the dialog says so). Nothing in the folder is ever changed.

## The index

- Walk the folder recursively. Skip hidden entries and `node_modules`, `.git`, `target`, `dist`, `build`, `__pycache__`, `.venv`, `venv`. Read files with the existing attachment reader (text and PDF; binary refused, 20 MB cap). Caps: 5,000 files and 50 MB of text per project; past that, Nart indexes what fits and says how many were left out.
- Chunks of about 1,200 characters with 200 overlapping, cut at paragraph, then line, then word boundaries. Each chunk keeps its file and starting line.
- Tables: `project_files(id, project_id, rel_path, size, mtime, status)`, `chunks(id, file_id, ord, start_line, text)`, `chunks_fts` (FTS5 over text), `chunk_vectors(chunk_id, vec BLOB)` (1024 × f32, normalized). All in the encrypted notebook.
- Updating: compare each file's size and mtime with what is stored; re-read changed files, drop removed ones. Runs when a project is opened, when its folder is set, from a **Re-index** button, and before a send in that project if the last check is more than 60 s old (in the background; the send uses what is indexed now).
- Progress is an event: files done of total, chunks waiting for meaning search.

## Meaning search

- The model is a catalog entry with role `embedding`, never offered for chat. The project view offers "Download the search model (640 MB)" when a folder is set and it is missing. Until it is there, search is keywords only and says so.
- A second `llama-server` runs it: `--embeddings --pooling last -c 8192 -ub 8192 -np 1`, same host, random port and API key rules as the chat engine, started when needed and stopped after 2 minutes idle. Vectors are requested in batches of 16 chunks.
- Queries get Qwen's instruction prefix: `Instruct: Given a question, retrieve passages from the user's files that answer it\nQuery: ` + question. Chunks are sent as they are.

## Retrieval per question

- Only for a page in a project with a folder. Query = the new message (plus the previous user message when the new one is under 12 words, for follow-ups).
- Keyword top 20 (BM25) and meaning top 20 (cosine, brute force), merged by reciprocal rank (k = 60). Take chunks in order while they fit the budget: min(context / 4, 1,500 tokens), counted as characters / 3.5 to stay on the safe side.
- The excerpts are saved with the user's message (`message_sources(message_id, ord, file, start_line, text)`), so Write again and the meter use the same text even if the file changed.
- Sent to the model only on the newest user turn, before the typed text:
  `<excerpt file="notes/plan.md" line="40">…</excerpt>`, with a one-line lead-in: `Excerpts from the project's folder that may help:`. Older turns are sent without their excerpts.
- Under the reply: **From your folder:** the file names (tooltip: path and line); clicking one opens the file with the system's default app.

## Calls made by Claude (owner to check)

- Caps: 5,000 files and 50 MB of text per project; chunk 1,200/200; budget min(context/4, 1,500 tokens).
- Excerpts only on the newest turn (keeps laptop context free); earlier ones stay visible under their replies.
- Deleting a project keeps its pages.
- Embedding engine stopped after 2 minutes idle to give the RAM back.
