DROP INDEX `apple_watch_profile_use_consumed_idx` ON `apple_watch_profile_use`;--> statement-breakpoint
CREATE INDEX `apple_watch_profile_use_device_idx` ON `apple_watch_profile_use` (`device_id`);--> statement-breakpoint
ALTER TABLE `apple_watch_profile_use` DROP PRIMARY KEY;--> statement-breakpoint
UPDATE `apple_watch_profile_use` SET `consumed_at` = `updated_at` WHERE `consumed_at` IS NULL;--> statement-breakpoint
ALTER TABLE `apple_watch_profile_use` MODIFY COLUMN `consumed_at` datetime(3) NOT NULL;--> statement-breakpoint
ALTER TABLE `apple_watch_profile_use` ADD `expires_at` datetime(3);--> statement-breakpoint
UPDATE `apple_watch_profile_use` SET `expires_at` = DATE_ADD(`created_at`, INTERVAL 2 DAY) WHERE `expires_at` IS NULL;--> statement-breakpoint
ALTER TABLE `apple_watch_profile_use` MODIFY COLUMN `expires_at` datetime(3) NOT NULL;--> statement-breakpoint
ALTER TABLE `apple_watch_profile_use` ADD PRIMARY KEY (`device_id`,`token_hash`);--> statement-breakpoint
DROP INDEX `apple_watch_profile_use_device_idx` ON `apple_watch_profile_use`;--> statement-breakpoint
CREATE INDEX `apple_watch_profile_use_expires_idx` ON `apple_watch_profile_use` (`expires_at`);