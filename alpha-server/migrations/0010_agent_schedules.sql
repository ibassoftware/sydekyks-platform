CREATE TABLE agent_schedules (
    workspace text NOT NULL REFERENCES workspaces(id),
    agent text NOT NULL,
    owner_account uuid NOT NULL REFERENCES accounts(id),
    revision uuid NOT NULL,
    enabled boolean NOT NULL,
    minutes integer NOT NULL CHECK (minutes >= 30),
    daily_at time,
    timezone text NOT NULL,
    task text NOT NULL CHECK (length(task) BETWEEN 1 AND 8000),
    next_at timestamptz NOT NULL,
    lease_until timestamptz,
    last_at timestamptz,
    last_run text,
    last_outcome text,
    PRIMARY KEY (workspace,agent)
);
CREATE INDEX agent_schedule_due ON agent_schedules(next_at) WHERE enabled;
