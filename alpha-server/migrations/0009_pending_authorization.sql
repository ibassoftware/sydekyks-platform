-- Resume an unfinished hosted sign-in for the workspace manager who initiated it.
ALTER TABLE composio_links
  ADD COLUMN link_actor text,
  ADD COLUMN link_nonce bytea,
  ADD COLUMN link_ciphertext bytea,
  ADD COLUMN link_created_at timestamptz;
