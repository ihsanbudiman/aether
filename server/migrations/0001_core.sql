CREATE TABLE server_identity (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    instance_id text NOT NULL DEFAULT gen_random_uuid()::text
);
INSERT INTO server_identity DEFAULT VALUES;

CREATE TABLE workspaces (
    id text PRIMARY KEY,
    name text NOT NULL CHECK (btrim(name) <> ''),
    archived boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0)
);
CREATE TABLE members (
    id text PRIMARY KEY,
    name text NOT NULL CHECK (btrim(name) <> ''),
    disabled boolean NOT NULL DEFAULT false
);
CREATE TABLE memberships (
    member_id text REFERENCES members(id),
    workspace_id text REFERENCES workspaces(id),
    role text NOT NULL CHECK (role IN ('viewer', 'editor')),
    PRIMARY KEY (member_id, workspace_id)
);
CREATE INDEX memberships_by_workspace ON memberships (workspace_id);
CREATE TABLE api_keys (
    id text PRIMARY KEY,
    member_id text NOT NULL REFERENCES members(id),
    verifier bytea NOT NULL UNIQUE CHECK (octet_length(verifier) = 32),
    expires_at bigint NOT NULL,
    revoked boolean NOT NULL DEFAULT false,
    last_used_at bigint
);
CREATE INDEX api_keys_by_member ON api_keys (member_id);
CREATE TABLE activity (
    at bigint NOT NULL,
    actor text NOT NULL,
    action text NOT NULL,
    target text NOT NULL,
    result text NOT NULL
);
CREATE INDEX activity_by_time ON activity (at DESC);
CREATE INDEX activity_by_target ON activity (target, at DESC);
CREATE INDEX activity_by_actor ON activity (actor, at DESC);

-- A null item is a tombstone. Keep its kind and version even after deletion.
CREATE TABLE items (
    workspace_id text REFERENCES workspaces(id),
    id text,
    version bigint NOT NULL CHECK (version > 0),
    kind text NOT NULL CHECK (kind IN ('folder', 'http', 'grpc', 'websocket')),
    entry_bytes integer NOT NULL CHECK (entry_bytes > 0),
    parent_id text,
    item jsonb,
    PRIMARY KEY (workspace_id, id),
    FOREIGN KEY (workspace_id, parent_id) REFERENCES items(workspace_id, id),
    CHECK (id <> parent_id),
    CHECK (item IS NOT NULL OR parent_id IS NULL),
    CHECK (item IS NULL OR (item->>'id' = id AND item->'kind'->>'type' = kind))
);
CREATE INDEX items_by_parent ON items (workspace_id, parent_id) WHERE item IS NOT NULL;

CREATE TABLE revisions (
    workspace_id text,
    revision bigint CHECK (revision > 0),
    author text NOT NULL,
    saved_at bigint NOT NULL,
    action text NOT NULL CHECK (action IN ('create', 'update', 'delete', 'restore')),
    item_id text NOT NULL,
    version bigint NOT NULL CHECK (version > 0),
    item jsonb,
    PRIMARY KEY (workspace_id, revision),
    FOREIGN KEY (workspace_id, item_id) REFERENCES items(workspace_id, id),
    UNIQUE (workspace_id, item_id, version),
    CHECK ((action = 'delete') = (item IS NULL))
);

-- The workspace row serializes reservation, checks and commit for this key.
CREATE TABLE operations (
    workspace_id text REFERENCES workspaces(id),
    member_id text REFERENCES members(id),
    operation_id text,
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    status smallint NOT NULL CHECK (status IN (200, 409, 412)),
    revision bigint,
    version bigint CHECK (version > 0),
    PRIMARY KEY (workspace_id, member_id, operation_id),
    FOREIGN KEY (workspace_id, revision) REFERENCES revisions(workspace_id, revision),
    CHECK ((status = 200) = (revision IS NOT NULL)),
    CHECK ((status = 200) = (version IS NOT NULL))
);
