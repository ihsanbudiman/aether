-- The singleton is also the durable record that setup has been consumed.
CREATE TABLE admin_account (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    username text NOT NULL,
    password_hash text NOT NULL,
    totp_secret bytea NOT NULL CHECK (octet_length(totp_secret) = 20),
    last_step bigint NOT NULL DEFAULT -1,
    recovery_hashes bytea[] NOT NULL
);

CREATE TABLE admin_sessions (
    verifier bytea PRIMARY KEY CHECK (octet_length(verifier) = 32),
    authenticated boolean NOT NULL,
    expires_at bigint NOT NULL
);
CREATE INDEX admin_session_expiry ON admin_sessions (expires_at);

-- Separate budgets keep anonymous callers out of the step-up budget.
CREATE TABLE admin_limits (
    scope text PRIMARY KEY,
    started_at bigint NOT NULL DEFAULT 0,
    attempts integer NOT NULL DEFAULT 0
);
INSERT INTO admin_limits (scope) VALUES ('session'), ('setup'), ('login'), ('step_up');
