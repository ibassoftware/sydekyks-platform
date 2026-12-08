CREATE TABLE agent_portraits (
    workspace text NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    agent text NOT NULL,
    id uuid NOT NULL UNIQUE,
    jpeg bytea NOT NULL CHECK (octet_length(jpeg) BETWEEN 1 AND 1048576),
    PRIMARY KEY (workspace, agent)
);
