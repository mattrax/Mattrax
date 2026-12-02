CREATE TABLE `application_usage_daily` (
	`device_id` varchar(255) NOT NULL,
	`organization_id` varchar(255) NOT NULL,
	`bundle_id` varchar(255) NOT NULL,
	`name` varchar(255),
	`day` varchar(10) NOT NULL,
	`active_seconds` int NOT NULL DEFAULT 0,
	`last_reported_at` datetime(3) NOT NULL,
	CONSTRAINT PRIMARY KEY(`device_id`,`bundle_id`,`day`)
);
--> statement-breakpoint
CREATE TABLE `licensed_software` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`name` varchar(255) NOT NULL,
	`vendor` varchar(255),
	`platform` varchar(16) NOT NULL,
	`identifier` varchar(255),
	`license_metric` varchar(16) NOT NULL DEFAULT 'per-device',
	`seats_owned` int NOT NULL DEFAULT 0,
	`renewal_at` datetime(3),
	`annual_cost_cents` int,
	`currency` varchar(3),
	`notes` text,
	`created_by_account_id` varchar(255),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `licensed_software_tenant_title_unique` UNIQUE INDEX(`organization_id`,`platform`,`identifier`)
);
--> statement-breakpoint
ALTER TABLE `organization` ADD `application_usage_enabled` boolean DEFAULT true NOT NULL;--> statement-breakpoint
ALTER TABLE `organization` ADD `application_usage_retention_days` int DEFAULT 365 NOT NULL;--> statement-breakpoint
CREATE INDEX `application_usage_org_day_bundle_idx` ON `application_usage_daily` (`organization_id`,`day`,`bundle_id`);--> statement-breakpoint
CREATE INDEX `licensed_software_tenant_idx` ON `licensed_software` (`organization_id`,`name`);--> statement-breakpoint
ALTER TABLE `application_usage_daily` ADD CONSTRAINT `application_usage_daily_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `application_usage_daily` ADD CONSTRAINT `application_usage_daily_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `licensed_software` ADD CONSTRAINT `licensed_software_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `licensed_software` ADD CONSTRAINT `licensed_software_created_by_account_id_account_id_fkey` FOREIGN KEY (`created_by_account_id`) REFERENCES `account`(`id`) ON DELETE SET NULL;