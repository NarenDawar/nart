-- Migration 008: a project's folder index. Rows are copies of the folder's text,
-- kept in the encrypted notebook; nothing in the folder is ever changed.
ALTER TABLE projects ADD COLUMN indexed_at INTEGER;
CREATE TABLE project_files (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  rel_path TEXT NOT NULL,
  size INTEGER NOT NULL,
  mtime INTEGER NOT NULL,
  status TEXT NOT NULL,            -- 'ok' or 'skipped'
  note TEXT,                       -- why it was skipped, plain words
  UNIQUE(project_id, rel_path)
);
CREATE TABLE chunks (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  file_id INTEGER NOT NULL REFERENCES project_files(id) ON DELETE CASCADE,
  ord INTEGER NOT NULL,
  start_line INTEGER NOT NULL,
  text TEXT NOT NULL
);
CREATE INDEX chunks_file ON chunks(file_id);
CREATE VIRTUAL TABLE chunks_fts USING fts5(text, tokenize = 'porter unicode61 remove_diacritics 2');
CREATE TRIGGER chunks_fts_insert AFTER INSERT ON chunks BEGIN
  INSERT INTO chunks_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER chunks_fts_delete AFTER DELETE ON chunks BEGIN
  DELETE FROM chunks_fts WHERE rowid = old.id;
END;
