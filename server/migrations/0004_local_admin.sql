-- Existing admins keep their authenticator. A local password-only account
-- has no seed, used time step or recovery codes.
ALTER TABLE admin_account
    ALTER COLUMN totp_secret DROP NOT NULL,
    ADD CONSTRAINT local_admin_factors CHECK (
        totp_secret IS NOT NULL OR (last_step = -1 AND cardinality(recovery_hashes) = 0)
    );
