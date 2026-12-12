-- Migration 006: "About you", facts the person approved, added to every page's system prompt.
CREATE TABLE about_facts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  text TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
