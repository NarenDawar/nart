-- Migration 009: one meaning vector per chunk (256 floats, little-endian f32,
-- unit length), made by the search model. Gone with its chunk.
CREATE TABLE chunk_vectors (
  chunk_id INTEGER PRIMARY KEY REFERENCES chunks(id) ON DELETE CASCADE,
  vec BLOB NOT NULL
);
