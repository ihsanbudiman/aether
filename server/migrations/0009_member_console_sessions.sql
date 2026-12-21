-- Bind authenticated web sessions to a member row and an explicit session kind
-- ('admin' for the server administrator, 'member' for normal members).
-- Existing authenticated admin sessions are invalidated on upgrade so every
-- authenticated row satisfies the identity constraint cleanly.
DELETE FROM admin_sessions WHERE authenticated;

-- Defensive backfill in case a legacy database still had an unlinked admin_account row.
DO $$
DECLARE
    admin_row RECORD;
    new_member_id text;
    inferred_email text;
BEGIN
    SELECT username, password_hash INTO admin_row
    FROM admin_account WHERE singleton AND member_id IS NULL;
    IF FOUND THEN
        new_member_id := gen_random_uuid()::text;
        inferred_email := CASE
            WHEN position('@' IN btrim(admin_row.username)) > 1
            THEN lower(btrim(admin_row.username))
            ELSE NULL
        END;
        INSERT INTO members (id, name, email, password_hash, disabled, must_change_password, is_server_admin)
        VALUES (new_member_id, admin_row.username, inferred_email, admin_row.password_hash, false, false, true);
        UPDATE admin_account SET member_id = new_member_id WHERE singleton;
    END IF;
END $$;

ALTER TABLE admin_sessions
    ADD COLUMN member_id text REFERENCES members(id),
    ADD COLUMN kind text CHECK (kind IS NULL OR kind IN ('admin', 'member')),
    ADD CONSTRAINT admin_sessions_auth_identity CHECK (
        (NOT authenticated AND member_id IS NULL AND kind IS NULL)
        OR (authenticated AND member_id IS NOT NULL AND kind IS NOT NULL)
    ),
    ADD CONSTRAINT admin_sessions_pending_totp_admin_only CHECK (
        pending_totp IS NULL OR kind = 'admin'
    );

CREATE INDEX admin_sessions_by_member
    ON admin_sessions (member_id) WHERE member_id IS NOT NULL;
