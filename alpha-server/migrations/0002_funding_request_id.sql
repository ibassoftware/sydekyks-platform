ALTER TABLE funding_journal
    ADD COLUMN request_id text,
    ADD COLUMN start_new_period boolean NOT NULL DEFAULT false;

CREATE UNIQUE INDEX funding_journal_request_once
    ON funding_journal (workspace, request_id)
    WHERE request_id IS NOT NULL;
