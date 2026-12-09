-- Migration 004: blind A/B comparisons.
-- A session is one prompt answered by two models, side by side. Which model
-- is A and which is B was decided when the session was made. The model ids
-- carry no foreign key on purpose: removing a model from the library must
-- not delete or block its comparisons, so each side also keeps the model's
-- name as it was at the time.
CREATE TABLE compare_sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    prompt TEXT NOT NULL,
    model_a INTEGER NOT NULL,
    name_a TEXT NOT NULL,
    model_b INTEGER NOT NULL,
    name_b TEXT NOT NULL,
    answer_a TEXT NOT NULL DEFAULT '',
    answer_b TEXT NOT NULL DEFAULT '',
    status_a TEXT NOT NULL DEFAULT 'pending'
        CHECK (status_a IN ('pending', 'running', 'done', 'failed')),
    status_b TEXT NOT NULL DEFAULT 'pending'
        CHECK (status_b IN ('pending', 'running', 'done', 'failed')),
    created_at INTEGER NOT NULL
);

-- One vote per session. The primary key is what stops a second vote.
CREATE TABLE compare_votes (
    session_id INTEGER PRIMARY KEY REFERENCES compare_sessions(id) ON DELETE CASCADE,
    verdict TEXT NOT NULL CHECK (verdict IN ('a', 'b', 'tie', 'both_bad')),
    voted_at INTEGER NOT NULL
);
