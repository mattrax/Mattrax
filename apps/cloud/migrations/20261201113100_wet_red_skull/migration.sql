DROP INDEX `user_vpp_assignment_apple_account_unique` ON `user_vpp_assignment`;--> statement-breakpoint
DROP INDEX `user_vpp_assignment_asset_idx` ON `user_vpp_assignment`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` MODIFY COLUMN `client_user_id` varchar(320);--> statement-breakpoint
ALTER TABLE `organization` ADD `apple_watch_enrollment_enabled` boolean DEFAULT false NOT NULL;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` ADD `active_client_user_id` varchar(320) GENERATED ALWAYS AS (case when `state` = 'assigned' then `client_user_id` else null end) STORED;--> statement-breakpoint
CREATE INDEX `device_apple_paired_phone_idx` ON `device_apple` (`paired_phone_udid`);--> statement-breakpoint
CREATE UNIQUE INDEX `user_vpp_assignment_apple_account_unique` ON `user_vpp_assignment` (`organization_id`,`adam_id`,`active_client_user_id`);--> statement-breakpoint
CREATE INDEX `user_vpp_assignment_user_idx` ON `user_vpp_assignment` (`user_id`);--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` DROP FOREIGN KEY `user_vpp_assignment_organization_id_organization_id_fkey`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` ADD CONSTRAINT `user_vpp_assignment_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` DROP FOREIGN KEY `user_vpp_assignment_user_id_user_id_fkey`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` ADD CONSTRAINT `user_vpp_assignment_user_id_user_id_fkey` FOREIGN KEY (`user_id`) REFERENCES `user`(`id`) ON DELETE CASCADE;