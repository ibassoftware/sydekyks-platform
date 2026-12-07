-- A NULL task follows the published agent job. Existing schedule-specific tasks retain their text.
ALTER TABLE agent_schedules ALTER COLUMN task DROP NOT NULL;
