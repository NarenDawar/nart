-- Migration 011: pictures (feature 5).
-- A model's picture add-on (llama.cpp mmproj), downloaded on first use.
ALTER TABLE models ADD COLUMN projector_path TEXT;
-- A picture attachment: the processed JPEG, its token cost and size in
-- pixels. NULL for text files, whose words stay in extracted_text.
ALTER TABLE attachments ADD COLUMN image BLOB;
ALTER TABLE attachments ADD COLUMN image_tokens INTEGER;
ALTER TABLE attachments ADD COLUMN image_width INTEGER;
ALTER TABLE attachments ADD COLUMN image_height INTEGER;
