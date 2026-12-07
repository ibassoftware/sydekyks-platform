CREATE TABLE odoo_lead_actions (
    workspace text NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    run_id text NOT NULL,
    requested_by uuid NOT NULL,
    revision uuid NOT NULL,
    leads jsonb NOT NULL,
    receipts jsonb NOT NULL DEFAULT '[]'::jsonb,
    status text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'processing', 'completed', 'incomplete')),
    confirmed_at timestamptz,
    PRIMARY KEY (workspace, run_id)
);

CREATE TABLE odoo_lead_dispatches (
    workspace text NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    revision uuid NOT NULL,
    fingerprint bytea NOT NULL,
    record_id bigint CHECK (record_id > 0),
    PRIMARY KEY (workspace, revision, fingerprint)
);
