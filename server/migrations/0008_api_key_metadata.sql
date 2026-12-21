-- Optional label and creation time for self-service API keys.
ALTER TABLE api_keys
    ADD COLUMN label text CHECK (label IS NULL OR (btrim(label) <> '' AND char_length(label) <= 128)),
    ADD COLUMN created_at bigint;
