CREATE TABLE odoo_connections (
    workspace text PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL,
    origin text NOT NULL,
    company_id bigint NOT NULL CHECK (company_id > 0),
    revision uuid NOT NULL,
    checked_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE odoo_connection_events (
    workspace text NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    event uuid NOT NULL,
    actor uuid NOT NULL,
    action text NOT NULL CHECK (action IN ('connect', 'disconnect')),
    happened_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace, event)
);
