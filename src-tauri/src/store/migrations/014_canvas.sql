-- Migration 014: canvas. One working document per conversation, and the
-- replies that rewrote it.
CREATE TABLE canvases (
  conversation_id INTEGER PRIMARY KEY REFERENCES conversations(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  lang TEXT,
  content TEXT NOT NULL,
  previous TEXT,
  open INTEGER NOT NULL DEFAULT 1,
  updated_at INTEGER NOT NULL
);
CREATE TABLE canvas_replies (
  message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
);
