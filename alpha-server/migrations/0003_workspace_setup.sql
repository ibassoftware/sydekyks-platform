CREATE TABLE workspace_setup_receipts (
    workspace text PRIMARY KEY REFERENCES workspaces(id),
    terms jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
