CREATE TABLE icypeas_connections (
    workspace text PRIMARY KEY REFERENCES workspaces(id),
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext bytea NOT NULL,
    unit_microusd integer NOT NULL CHECK (unit_microusd BETWEEN 1 AND 1000000),
    revision uuid NOT NULL
);
