CREATE TABLE `patch_policy` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`application_id` varchar(255) NOT NULL,
	`name` varchar(255) NOT NULL,
	`platform` varchar(16) NOT NULL,
	`minimum_version` varchar(255),
	`target_version` varchar(255),
	`allow_downgrade` boolean NOT NULL DEFAULT false,
	`patch_unknown` boolean NOT NULL DEFAULT false,
	`delivery` varchar(16) NOT NULL DEFAULT 'automatic',
	`action` varchar(16) NOT NULL DEFAULT 'enforce',
	`deferral_days` int NOT NULL DEFAULT 0,
	`deadline_days` int NOT NULL DEFAULT 7,
	`retry_limit` int NOT NULL DEFAULT 2,
	`enabled` boolean NOT NULL DEFAULT true,
	`priority` int NOT NULL DEFAULT 0,
	`created_by_account_id` varchar(255),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL
);
--> statement-breakpoint
CREATE TABLE `patch_policy_assignment` (
	`patch_policy_id` varchar(255) NOT NULL,
	`organization_id` varchar(255) NOT NULL,
	`target_type` varchar(16) NOT NULL,
	`target_id` varchar(255) NOT NULL,
	`mode` varchar(16) NOT NULL DEFAULT 'include',
	`created_at` datetime(3) NOT NULL,
	CONSTRAINT PRIMARY KEY(`patch_policy_id`,`target_type`,`target_id`)
);
--> statement-breakpoint
CREATE TABLE `patch_update` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`patch_policy_id` varchar(255) NOT NULL,
	`application_id` varchar(255) NOT NULL,
	`device_id` varchar(255) NOT NULL,
	`bundle_id` varchar(255) NOT NULL,
	`from_version` varchar(255),
	`target_version` varchar(255),
	`status` varchar(16) NOT NULL DEFAULT 'queued',
	`defer_until` datetime(3),
	`deadline` datetime(3) NOT NULL,
	`attempt_count` int NOT NULL DEFAULT 1,
	`last_attempt_at` datetime(3),
	`completed_at` datetime(3),
	`detail` text,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `patch_update_policy_device_unique` UNIQUE INDEX(`patch_policy_id`,`device_id`)
);
--> statement-breakpoint
CREATE INDEX `patch_policy_organization_idx` ON `patch_policy` (`organization_id`,`name`);--> statement-breakpoint
CREATE INDEX `patch_policy_application_idx` ON `patch_policy` (`application_id`);--> statement-breakpoint
CREATE INDEX `patch_policy_created_by_idx` ON `patch_policy` (`created_by_account_id`);--> statement-breakpoint
CREATE INDEX `patch_policy_assignment_target_idx` ON `patch_policy_assignment` (`target_type`,`target_id`);--> statement-breakpoint
CREATE INDEX `patch_policy_assignment_organization_idx` ON `patch_policy_assignment` (`organization_id`);--> statement-breakpoint
CREATE INDEX `patch_update_organization_status_idx` ON `patch_update` (`organization_id`,`status`);--> statement-breakpoint
CREATE INDEX `patch_update_device_idx` ON `patch_update` (`device_id`);--> statement-breakpoint
CREATE INDEX `patch_update_application_idx` ON `patch_update` (`application_id`);--> statement-breakpoint
ALTER TABLE `patch_policy` ADD CONSTRAINT `patch_policy_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_policy` ADD CONSTRAINT `patch_policy_application_id_application_id_fkey` FOREIGN KEY (`application_id`) REFERENCES `application`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_policy` ADD CONSTRAINT `patch_policy_created_by_account_id_account_id_fkey` FOREIGN KEY (`created_by_account_id`) REFERENCES `account`(`id`) ON DELETE SET NULL;--> statement-breakpoint
ALTER TABLE `patch_policy_assignment` ADD CONSTRAINT `patch_policy_assignment_patch_policy_id_patch_policy_id_fkey` FOREIGN KEY (`patch_policy_id`) REFERENCES `patch_policy`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_policy_assignment` ADD CONSTRAINT `patch_policy_assignment_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_update` ADD CONSTRAINT `patch_update_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_update` ADD CONSTRAINT `patch_update_patch_policy_id_patch_policy_id_fkey` FOREIGN KEY (`patch_policy_id`) REFERENCES `patch_policy`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_update` ADD CONSTRAINT `patch_update_application_id_application_id_fkey` FOREIGN KEY (`application_id`) REFERENCES `application`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `patch_update` ADD CONSTRAINT `patch_update_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;