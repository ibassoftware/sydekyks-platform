CREATE TABLE operator_reconciliation (
    workspace text NOT NULL REFERENCES workspaces(id),
    run_id text NOT NULL,
    llm_units bigint NOT NULL CHECK (llm_units >= 0),
    tool_units bigint NOT NULL CHECK (tool_units >= 0),
    evidence text NOT NULL,
    outcome text NOT NULL CHECK (outcome IN ('charged','undispatched')),
    applied_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace, run_id)
);
