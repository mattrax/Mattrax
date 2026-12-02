CREATE TABLE `security_agent` (
	`device_id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`platform` varchar(16) NOT NULL,
	`product` varchar(255) NOT NULL,
	`version` varchar(255),
	`installed` boolean NOT NULL,
	`running` boolean NOT NULL,
	`source` varchar(16) NOT NULL DEFAULT 'mattrax-agent',
	`last_check_in_at` datetime(3),
	`last_detection_at` datetime(3),
	`last_detection_severity` varchar(16),
	`notified_unhealthy_at` datetime(3),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL
);
--> statement-breakpoint
CREATE TABLE `security_event` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`device_id` varchar(255) NOT NULL,
	`provider_id` varchar(255),
	`provider_kind` varchar(32) NOT NULL,
	`dedupe_key` varchar(255) NOT NULL,
	`external_id` varchar(255),
	`threat_name` varchar(255) NOT NULL,
	`path` text,
	`action` varchar(16) NOT NULL,
	`severity` varchar(16) NOT NULL,
	`occurred_at` datetime(3) NOT NULL,
	`received_at` datetime(3) NOT NULL,
	`product` varchar(255),
	`product_version` varchar(255),
	`detail` text,
	`occurrence_count` int NOT NULL DEFAULT 1,
	`notified_at` datetime(3),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `security_event_organization_dedupe_unique` UNIQUE INDEX(`organization_id`,`dedupe_key`)
);
--> statement-breakpoint
CREATE TABLE `security_provider` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`kind` varchar(32) NOT NULL,
	`name` varchar(255) NOT NULL,
	`status` varchar(16) NOT NULL DEFAULT 'active',
	`credential_sealed` text,
	`credential_suffix` varchar(4),
	`ingest_token_hash` varchar(64),
	`ingest_token_suffix` varchar(4),
	`poll_url` text,
	`last_report_at` datetime(3),
	`last_error` varchar(255),
	`enabled` boolean NOT NULL DEFAULT true,
	`created_by_account_id` varchar(255),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `security_provider_ingest_token_unique` UNIQUE INDEX(`ingest_token_hash`)
);
--> statement-breakpoint
CREATE TABLE `security_settings` (
	`organization_id` varchar(255) PRIMARY KEY,
	`require_endpoint_protection` boolean NOT NULL DEFAULT false,
	`retention_days` int NOT NULL DEFAULT 90,
	`notification_emails` json,
	`created_by_account_id` varchar(255),
	`updated_by_account_id` varchar(255),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL
);
--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_product` varchar(255);--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_version` varchar(255);--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_installed` boolean;--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_running` boolean;--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_source` varchar(16);--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_checked_in_at` datetime(3);--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_last_detection_at` datetime(3);--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_last_detection_severity` varchar(16);--> statement-breakpoint
CREATE INDEX `security_agent_organization_product_idx` ON `security_agent` (`organization_id`,`product`);--> statement-breakpoint
CREATE INDEX `security_agent_notified_idx` ON `security_agent` (`notified_unhealthy_at`);--> statement-breakpoint
CREATE INDEX `security_event_organization_occurred_idx` ON `security_event` (`organization_id`,`occurred_at`,`id`);--> statement-breakpoint
CREATE INDEX `security_event_device_occurred_idx` ON `security_event` (`device_id`,`occurred_at`);--> statement-breakpoint
CREATE INDEX `security_event_provider_idx` ON `security_event` (`provider_id`);--> statement-breakpoint
CREATE INDEX `security_event_notified_idx` ON `security_event` (`notified_at`);--> statement-breakpoint
CREATE INDEX `security_provider_organization_created_idx` ON `security_provider` (`organization_id`,`created_at`);--> statement-breakpoint
CREATE INDEX `security_provider_created_by_idx` ON `security_provider` (`created_by_account_id`);--> statement-breakpoint
CREATE INDEX `security_settings_created_by_idx` ON `security_settings` (`created_by_account_id`);--> statement-breakpoint
CREATE INDEX `security_settings_updated_by_idx` ON `security_settings` (`updated_by_account_id`);--> statement-breakpoint
ALTER TABLE `security_agent` ADD CONSTRAINT `security_agent_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_agent` ADD CONSTRAINT `security_agent_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_event` ADD CONSTRAINT `security_event_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_event` ADD CONSTRAINT `security_event_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_event` ADD CONSTRAINT `security_event_provider_id_security_provider_id_fkey` FOREIGN KEY (`provider_id`) REFERENCES `security_provider`(`id`) ON DELETE SET NULL;--> statement-breakpoint
ALTER TABLE `security_provider` ADD CONSTRAINT `security_provider_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_provider` ADD CONSTRAINT `security_provider_created_by_account_id_account_id_fkey` FOREIGN KEY (`created_by_account_id`) REFERENCES `account`(`id`) ON DELETE SET NULL;--> statement-breakpoint
ALTER TABLE `security_settings` ADD CONSTRAINT `security_settings_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_settings` ADD CONSTRAINT `security_settings_created_by_account_id_account_id_fkey` FOREIGN KEY (`created_by_account_id`) REFERENCES `account`(`id`) ON DELETE SET NULL;--> statement-breakpoint
ALTER TABLE `security_settings` ADD CONSTRAINT `security_settings_updated_by_account_id_account_id_fkey` FOREIGN KEY (`updated_by_account_id`) REFERENCES `account`(`id`) ON DELETE SET NULL;