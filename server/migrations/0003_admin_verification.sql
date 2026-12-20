-- Existing sessions, including recovery sessions, need a fresh authenticator check.
ALTER TABLE admin_sessions ADD COLUMN verified_until bigint NOT NULL DEFAULT 0;
