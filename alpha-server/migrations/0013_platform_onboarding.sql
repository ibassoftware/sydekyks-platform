CREATE TABLE platform_administrators (
    account uuid PRIMARY KEY REFERENCES accounts(id),
    home text NOT NULL REFERENCES workspaces(id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE founder_setup (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    email text NOT NULL,
    nonce uuid NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    last_sent timestamptz,
    claimed_by uuid REFERENCES platform_administrators(account)
);
CREATE TABLE owner_activations (
    account uuid PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    nonce uuid NOT NULL UNIQUE,
    workspace text NOT NULL REFERENCES workspaces(id),
    expires_at timestamptz NOT NULL
);
CREATE TABLE platform_actions (
    actor uuid NOT NULL REFERENCES platform_administrators(account),
    request_id uuid NOT NULL,
    workspace text NOT NULL REFERENCES workspaces(id),
    terms jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (actor, request_id)
);
