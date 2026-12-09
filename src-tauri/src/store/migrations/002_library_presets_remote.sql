-- Migration 002: model library, presets and remote engines (Plan 2).
-- Written to leave every Plan 1 row untouched. Plan 1 never wrote to
-- `presets`, so that table is rebuilt in place with its final shape; any
-- row a user did add by hand is kept (see the copy below).

-- Presets: one row per named bundle of a system prompt and sampling values.
-- NULL in a sampling column means "use the engine default".
ALTER TABLE presets RENAME TO presets_plan1;

CREATE TABLE presets (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    builtin INTEGER NOT NULL DEFAULT 0,
    system_prompt TEXT NOT NULL,
    temperature REAL,
    top_p REAL,
    top_k INTEGER,
    min_p REAL,
    repeat_penalty REAL,
    max_tokens INTEGER,
    context_size INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

-- The three built-in presets. Values follow common llama.cpp practice:
-- top_k 20 to 100 and min_p 0.02 to 0.1 trim the unlikely tail, and
-- repeat_penalty 1.0 (off) for exact answers, 1.1 where prose can loop.
-- max_tokens and context_size stay NULL so the model and the memory check
-- decide.
INSERT INTO presets
    (name, builtin, system_prompt, temperature, top_p, top_k, min_p,
     repeat_penalty, max_tokens, context_size, created_at, updated_at)
VALUES
    ('Balanced', 1, 'You are a helpful assistant. Answer clearly and plainly.',
     0.7, 0.9, 40, 0.05, 1.1, NULL, NULL,
     CAST(strftime('%s', 'now') AS INTEGER) * 1000,
     CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    ('Precise', 1, 'You are a careful assistant. Give exact, concise answers and say so when you are not sure.',
     0.2, 0.8, 20, 0.1, 1.0, NULL, NULL,
     CAST(strftime('%s', 'now') AS INTEGER) * 1000,
     CAST(strftime('%s', 'now') AS INTEGER) * 1000),
    ('Creative', 1, 'You are an imaginative writing partner. Be vivid and surprising, and keep to what the user asked for.',
     1.0, 0.95, 100, 0.05, 1.1, NULL, NULL,
     CAST(strftime('%s', 'now') AS INTEGER) * 1000,
     CAST(strftime('%s', 'now') AS INTEGER) * 1000);

-- Keep any user-made Plan 1 preset: name and prompt survive, sampling starts
-- at the engine default. A name that clashes (with a built-in, with an older
-- Plan 1 row, or with the form below) becomes 'NAME (Plan 1 id N)'. Every
-- renamed row ends in that form with its own id, and no kept-as-is name does,
-- so two rows can never end up with the same name and break UNIQUE.
INSERT INTO presets (name, builtin, system_prompt, created_at, updated_at)
SELECT CASE
           WHEN o.name IN (SELECT name FROM presets)
             OR o.name IN (SELECT name FROM presets_plan1 p WHERE p.id < o.id)
             OR o.name LIKE '% (Plan 1 id %)'
           THEN o.name || ' (Plan 1 id ' || o.id || ')'
           ELSE o.name
       END,
       0,
       o.system_prompt,
       CAST(strftime('%s', 'now') AS INTEGER) * 1000,
       CAST(strftime('%s', 'now') AS INTEGER) * 1000
FROM presets_plan1 o
WHERE o.builtin = 0
ORDER BY o.id;

DROP TABLE presets_plan1;

-- Preset ids were reassigned above, so a page must not keep an id that now
-- points at nothing (or, worse, silently at a different preset).
UPDATE conversations SET preset_id = NULL
WHERE preset_id IS NOT NULL AND preset_id NOT IN (SELECT id FROM presets);

-- Remote engines. `secret` is the connection secret; it lives only in this
-- encrypted database and is never logged.
CREATE TABLE remote_engines (
    id INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    url TEXT NOT NULL,
    secret TEXT NOT NULL,
    last_model TEXT,
    last_context INTEGER,
    created_at INTEGER NOT NULL
);

-- Which engine answers a page. `model_id` (local) and `preset_id` already
-- exist from Plan 1. Existing pages become 'local' pages.
ALTER TABLE conversations ADD COLUMN model_kind TEXT NOT NULL DEFAULT 'local'
    CHECK (model_kind IN ('local', 'remote'));
ALTER TABLE conversations ADD COLUMN remote_engine_id INTEGER
    REFERENCES remote_engines(id) ON DELETE SET NULL;
ALTER TABLE conversations ADD COLUMN remote_model TEXT;

-- Switch markers: a message of role 'system' whose `marker` holds JSON such
-- as {"switch":"model","to":"Qwen3.5 9B","where":"remote"}. NULL for every
-- ordinary message. (`models.last_used` already exists from Plan 1.)
ALTER TABLE messages ADD COLUMN marker TEXT;

-- Marker text must never be found by search: index ordinary messages only.
DROP TRIGGER messages_fts_insert;
DROP TRIGGER messages_fts_update;

CREATE TRIGGER messages_fts_insert AFTER INSERT ON messages
WHEN new.marker IS NULL
BEGIN
    INSERT INTO messages_fts(rowid, content) VALUES (new.id, new.content);
END;

-- Fires on content updates only. A marker is never updated today; if one ever
-- is (its `marker` column changing), this trigger must be extended.
CREATE TRIGGER messages_fts_update AFTER UPDATE OF content ON messages
BEGIN
    DELETE FROM messages_fts WHERE rowid = old.id;
    INSERT INTO messages_fts(rowid, content)
    SELECT new.id, new.content WHERE new.marker IS NULL;
END;
