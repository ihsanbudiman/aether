-- User credentials, server admin linkage, session key kinds, and workspace ownership/defaults.
ALTER TABLE members
    ADD COLUMN email text CHECK (email IS NULL OR btrim(email) <> ''),
    ADD COLUMN password_hash text,
    ADD COLUMN must_change_password boolean NOT NULL DEFAULT false,
    ADD COLUMN is_server_admin boolean NOT NULL DEFAULT false;

CREATE UNIQUE INDEX members_email_unique
    ON members (lower(email)) WHERE email IS NOT NULL;

ALTER TABLE admin_account
    ADD COLUMN member_id text UNIQUE REFERENCES members(id);

-- Backfill a server-admin member row for existing deployments upgrading from 0006.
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

ALTER TABLE workspaces
    ADD COLUMN owner_id text REFERENCES members(id),
    ADD COLUMN default_role text NOT NULL DEFAULT 'viewer'
        CHECK (default_role IN ('viewer', 'editor'));

-- NULL role in memberships means "inherit workspaces.default_role".
ALTER TABLE memberships
    ALTER COLUMN role DROP NOT NULL;

-- Distinguish desktop login sessions from manually issued API keys.
ALTER TABLE api_keys
    ADD COLUMN kind text NOT NULL DEFAULT 'api_key'
        CHECK (kind IN ('api_key', 'session'));
