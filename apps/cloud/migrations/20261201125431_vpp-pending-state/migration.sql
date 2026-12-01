ALTER TABLE `user_vpp_assignment` DROP INDEX `user_vpp_assignment_apple_account_unique`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` DROP COLUMN `active_client_user_id`;--> statement-breakpoint
ALTER TABLE `user_vpp_assignment` ADD `active_client_user_id` varchar(320) GENERATED ALWAYS AS (case when `state` in ('assigned', 'pending') then `client_user_id` else null end) STORED;--> statement-breakpoint
CREATE UNIQUE INDEX `user_vpp_assignment_apple_account_unique` ON `user_vpp_assignment` (`organization_id`,`adam_id`,`active_client_user_id`);