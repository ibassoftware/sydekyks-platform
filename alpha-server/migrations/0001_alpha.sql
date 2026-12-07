CREATE TABLE workspaces (
    id text PRIMARY KEY,
    data jsonb NOT NULL,
    version bigint NOT NULL DEFAULT 0,
    CHECK (data->>'id' = id)
);

CREATE TABLE accounts (
    id uuid PRIMARY KEY,
    email text NOT NULL UNIQUE CHECK (lower(email) = email),
    password_hash text NOT NULL
);

CREATE TABLE memberships (
    workspace text NOT NULL REFERENCES workspaces(id),
    account uuid NOT NULL REFERENCES accounts(id),
    person text NOT NULL,
    PRIMARY KEY (workspace, account),
    UNIQUE (workspace, person)
);

CREATE TABLE sessions (
    token_hash bytea PRIMARY KEY,
    account uuid NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_expiry ON sessions(expires_at);

CREATE TABLE provider_links (
    workspace text PRIMARY KEY REFERENCES workspaces(id),
    mode text NOT NULL CHECK (mode IN ('test','live')),
    status text NOT NULL CHECK (status IN ('connected','invalid')),
    nonce bytea,
    ciphertext bytea,
    CHECK ((mode = 'test' AND nonce IS NULL AND ciphertext IS NULL)
           OR (mode = 'live' AND length(nonce) = 12 AND ciphertext IS NOT NULL))
);

CREATE TABLE requests (
    workspace text NOT NULL REFERENCES workspaces(id),
    subject text NOT NULL,
    request_id text NOT NULL,
    payload_hash bytea NOT NULL,
    run_id text,
    PRIMARY KEY (workspace, subject, request_id)
);

CREATE TABLE credit_journal (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workspace text NOT NULL REFERENCES workspaces(id),
    run_id text NOT NULL,
    at timestamptz NOT NULL DEFAULT now(),
    status text NOT NULL,
    llm bigint NOT NULL CHECK (llm >= 0),
    tools bigint NOT NULL CHECK (tools >= 0),
    execution bigint NOT NULL CHECK (execution >= 0),
    held bigint NOT NULL CHECK (held >= 0)
);
CREATE INDEX credit_journal_run ON credit_journal(workspace, run_id, id);

CREATE TABLE funding_journal (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workspace text NOT NULL REFERENCES workspaces(id),
    at timestamptz NOT NULL DEFAULT now(),
    amount bigint NOT NULL CHECK (amount > 0),
    reason text NOT NULL
);

CREATE TABLE capture_outbox (
    workspace text NOT NULL REFERENCES workspaces(id),
    approval text NOT NULL,
    revision integer NOT NULL,
    receipt text NOT NULL UNIQUE,
    sender text NOT NULL,
    recipient text NOT NULL,
    subject text NOT NULL,
    body text NOT NULL,
    actor text NOT NULL,
    captured_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace, approval)
);

CREATE TABLE composio_links (
    workspace text PRIMARY KEY REFERENCES workspaces(id),
    subject text NOT NULL UNIQUE,
    account_id text NOT NULL UNIQUE,
    status text NOT NULL,
    changed_at timestamptz NOT NULL DEFAULT now()
);
