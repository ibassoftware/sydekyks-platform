CREATE TABLE analysis_sessions (
    workspace text NOT NULL,
    person text NOT NULL,
    agent text NOT NULL,
    subject uuid NOT NULL UNIQUE,
    remote_id text UNIQUE,
    PRIMARY KEY (workspace, person, agent),
    FOREIGN KEY (workspace, person) REFERENCES memberships(workspace, person) ON DELETE CASCADE
);

CREATE TABLE analysis_files (
    id uuid PRIMARY KEY,
    workspace text NOT NULL,
    person text NOT NULL,
    agent text NOT NULL,
    name text NOT NULL,
    path text NOT NULL,
    size bigint NOT NULL CHECK (size BETWEEN 1 AND 8388608),
    kind text NOT NULL CHECK (kind IN ('input', 'result')),
    sha256 text CHECK (sha256 IS NULL OR sha256 ~ '^[0-9a-f]{64}$'),
    CHECK (kind <> 'input' OR sha256 IS NOT NULL),
    ready boolean NOT NULL DEFAULT false,
    saved boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL DEFAULT now() + interval '24 hours',
    FOREIGN KEY (workspace, person, agent) REFERENCES analysis_sessions ON DELETE CASCADE,
    UNIQUE(workspace, person, agent, path)
);

CREATE INDEX analysis_files_scope ON analysis_files(workspace, person, agent, created_at);
