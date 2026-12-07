-- Migration 003: model ids are never reused.
-- Pages and messages remember a model by its `models.id` (no foreign key).
-- With a plain INTEGER PRIMARY KEY SQLite hands out the highest id again
-- after that row is deleted, so a page that used the deleted model would
-- silently resolve to the next model installed. AUTOINCREMENT keeps a
-- counter that only goes up. Rows keep their ids; the counter starts at
-- the highest id present (SQLite sets it when the rows are copied in).
-- Nothing references `models` by foreign key, and the table has no index
-- or trigger, so the rebuild touches no other object.
ALTER TABLE models RENAME TO models_old;

CREATE TABLE models (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    repo TEXT NOT NULL,
    file TEXT NOT NULL,
    quant TEXT,
    size_bytes INTEGER NOT NULL,
    license TEXT,
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    installed_at INTEGER NOT NULL,
    last_used INTEGER
);

INSERT INTO models
    (id, source, repo, file, quant, size_bytes, license, path, sha256, installed_at, last_used)
SELECT id, source, repo, file, quant, size_bytes, license, path, sha256, installed_at, last_used
FROM models_old
ORDER BY id;

DROP TABLE models_old;
