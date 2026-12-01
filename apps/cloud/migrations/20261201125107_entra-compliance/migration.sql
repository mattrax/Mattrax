CREATE TABLE `entra_compliance_config` (
	`organization_id` varchar(255) PRIMARY KEY,
	`enabled` boolean NOT NULL DEFAULT false,
	`platforms` json,
	`compliant_health_levels` json,
	`include_os_policy` boolean NOT NULL DEFAULT true,
	`unknown_is_non_compliant` boolean NOT NULL DEFAULT false,
	`grace_period_minutes` int NOT NULL DEFAULT 0,
	`report_webhook` boolean NOT NULL DEFAULT true,
	`report_windows_graph` boolean NOT NULL DEFAULT true,
	`sync_interval_minutes` int NOT NULL DEFAULT 60,
	`last_run_at` datetime(3),
	`last_error` text,
	`next_sync_at` datetime(3),
	`last_counts` json,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL
);
--> statement-breakpoint
CREATE TABLE `entra_compliance_device` (
	`organization_id` varchar(255) NOT NULL,
	`device_id` varchar(255) NOT NULL,
	`entra_device_id` varchar(255),
	`mapping_status` varchar(16) NOT NULL DEFAULT 'unmatched',
	`mapping_method` varchar(32) NOT NULL DEFAULT 'none',
	`last_state` varchar(16),
	`last_evaluated_state` varchar(16),
	`last_reasons` json,
	`non_compliant_since` datetime(3),
	`last_reported_at` datetime(3),
	`last_attempted_at` datetime(3),
	`last_error` text,
	`attempts` int NOT NULL DEFAULT 0,
	`next_attempt_at` datetime(3),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT PRIMARY KEY(`organization_id`,`device_id`)
);
--> statement-breakpoint
CREATE INDEX `entra_compliance_device_device_idx` ON `entra_compliance_device` (`device_id`);--> statement-breakpoint
CREATE INDEX `entra_compliance_device_organization_state_idx` ON `entra_compliance_device` (`organization_id`,`last_state`);--> statement-breakpoint
ALTER TABLE `entra_compliance_config` ADD CONSTRAINT `entra_compliance_config_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `entra_compliance_device` ADD CONSTRAINT `entra_compliance_device_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `entra_compliance_device` ADD CONSTRAINT `entra_compliance_device_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;--> statement-breakpoint
