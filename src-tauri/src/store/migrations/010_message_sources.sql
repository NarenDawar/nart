-- Migration 010: the folder excerpts sent with a user message. Copies, so a
-- regenerate sends the same text even after the folder changes.
CREATE TABLE message_sources (
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL,
  rel_path TEXT NOT NULL,
  start_line INTEGER NOT NULL,
  text TEXT NOT NULL,
  PRIMARY KEY (message_id, ord)
);
