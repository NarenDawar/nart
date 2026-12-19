-- Migration 013: connections (local MCP servers). env may hold tokens; the
-- whole database is encrypted.
CREATE TABLE mcp_servers (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  command TEXT NOT NULL,
  args TEXT NOT NULL DEFAULT '[]',
  env TEXT NOT NULL DEFAULT '{}',
  enabled INTEGER NOT NULL DEFAULT 1,
  confirmed INTEGER NOT NULL DEFAULT 0,
  tools_cache TEXT NOT NULL DEFAULT '[]',
  disabled_tools TEXT NOT NULL DEFAULT '[]',
  always_allow TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL
);
