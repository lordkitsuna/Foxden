-- How far a user's rustpiped watch history has been read (P20.9g): the
-- newest entry's time; later syncs read the history down to it.
ALTER TABLE rustpiped_accounts ADD COLUMN history_pulled_at timestamptz;
