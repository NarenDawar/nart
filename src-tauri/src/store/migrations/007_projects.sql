-- Migration 007: projects. A project has a name, instructions for its pages'
-- system prompt and an optional folder (indexed in a later migration).
CREATE TABLE projects (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  instructions TEXT NOT NULL DEFAULT '',
  folder TEXT,
  created_at INTEGER NOT NULL
);
ALTER TABLE conversations ADD COLUMN project_id INTEGER REFERENCES projects(id) ON DELETE SET NULL;
CREATE INDEX conversations_project ON conversations(project_id);
