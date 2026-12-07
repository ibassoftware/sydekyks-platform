-- Keep a prior file bound to its original remote mount after a chat reset.
ALTER TABLE analysis_files ADD COLUMN archived_session text;
