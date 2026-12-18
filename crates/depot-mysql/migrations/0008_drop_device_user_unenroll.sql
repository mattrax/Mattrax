-- User unenroll permission now comes from Android policies (MySQL 8).

DELETE FROM wake_rows WHERE reason = 'user_unenroll_changed';

ALTER TABLE devices DROP COLUMN user_unenroll_allowed;
