-- Migration 012: a reply's tool uses (feature 6).
-- `tool_uses` is a JSON array of the tools the model used while writing the
-- reply, in order (NULL: none). Each output is cut to 2,000 characters.
ALTER TABLE messages ADD COLUMN tool_uses TEXT;
