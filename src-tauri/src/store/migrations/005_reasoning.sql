-- Migration 005: a reply's thinking.
-- `reasoning` is the model's thinking before it answered (NULL: it did not
-- think). It is shown apart and never sent back to the model, and it is not
-- indexed for search. `thought_ms` is how long the thinking took.
ALTER TABLE messages ADD COLUMN reasoning TEXT;
ALTER TABLE messages ADD COLUMN thought_ms INTEGER;
