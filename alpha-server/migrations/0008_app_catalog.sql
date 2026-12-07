-- Preserve grants created before workspaces could connect more than one toolkit.
ALTER TABLE composio_links ADD COLUMN toolkit text NOT NULL DEFAULT 'gmail';
ALTER TABLE composio_links ADD COLUMN config_id text;
ALTER TABLE composio_links ADD COLUMN auth_free boolean NOT NULL DEFAULT false;
ALTER TABLE composio_links ALTER COLUMN account_id DROP NOT NULL;
ALTER TABLE composio_links DROP CONSTRAINT composio_links_pkey;
ALTER TABLE composio_links ADD PRIMARY KEY (workspace, toolkit);
