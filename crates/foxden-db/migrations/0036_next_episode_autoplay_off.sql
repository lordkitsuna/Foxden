-- "Play next episode automatically" is off for new users (Jellyfin has it
-- on): the next episode is offered near the end of one, not started
-- unasked. Existing users keep what they have.
ALTER TABLE users ALTER COLUMN enable_next_episode_auto_play SET DEFAULT false;
