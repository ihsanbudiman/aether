-- Persist server display name and temporary TOTP secret during optional 2FA setup.
ALTER TABLE server_identity ADD COLUMN IF NOT EXISTS name text;
ALTER TABLE admin_sessions ADD COLUMN IF NOT EXISTS pending_totp bytea
    CHECK (pending_totp IS NULL OR octet_length(pending_totp) = 20);
