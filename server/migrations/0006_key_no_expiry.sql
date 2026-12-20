-- Allow API keys with no expiration date (NULL expires_at).
ALTER TABLE api_keys ALTER COLUMN expires_at DROP NOT NULL;
