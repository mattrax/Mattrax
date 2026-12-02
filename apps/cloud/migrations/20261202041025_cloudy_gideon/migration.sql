CREATE TABLE `apple_watch_profile_use` (
	`device_id` varchar(255) PRIMARY KEY,
	`token_hash` varchar(255) NOT NULL,
	`consumed_at` datetime(3),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL
);
--> statement-breakpoint
CREATE TABLE `user_vpp_seat_release` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`user_id` varchar(255),
	`adam_id` varchar(32) NOT NULL,
	`client_user_id` varchar(320) NOT NULL,
	`state` varchar(16) NOT NULL,
	`reason` varchar(16) NOT NULL,
	`attempts` int NOT NULL DEFAULT 0,
	`last_error` text,
	`claimed_at` datetime(3),
	`released_at` datetime(3),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `user_vpp_seat_release_account_unique` UNIQUE INDEX(`organization_id`,`adam_id`,`client_user_id`)
);
--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` DROP INDEX `user_vpp_assignment_apple_account_unique`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` DROP COLUMN `active_client_user_id`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` ADD `active_client_user_id` varchar(320) GENERATED ALWAYS AS (case when `state` in ('assigned', 'pending', 'releasing') then `client_user_id` else null end) STORED;--> statement-breakpoint
CREATE UNIQUE INDEX `user_vpp_assignment_apple_account_unique` ON `user_vpp_assignment` (`organization_id`,`adam_id`,`active_client_user_id`);--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` ADD `scope_missing_at` datetime(3);--> statement-breakpoint
CREATE INDEX `apple_watch_profile_use_consumed_idx` ON `apple_watch_profile_use` (`consumed_at`);--> statement-breakpoint
CREATE INDEX `user_vpp_seat_release_pending_idx` ON `user_vpp_seat_release` (`organization_id`,`released_at`);--> statement-breakpoint
ALTER TABLE `apple_watch_profile_use` ADD CONSTRAINT `apple_watch_profile_use_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `user_vpp_seat_release` ADD CONSTRAINT `user_vpp_seat_release_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;