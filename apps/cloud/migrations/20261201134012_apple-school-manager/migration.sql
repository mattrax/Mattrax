CREATE TABLE `apple_school_manager` (
	`organization_id` varchar(255) PRIMARY KEY,
	`encrypted_api_credential` text,
	`api_credential_expires_at` datetime(3),
	`apple_org_id` varchar(255),
	`apple_org_name` varchar(255),
	`mdm_server_id` varchar(255),
	`profile_uuid` varchar(255),
	`status` varchar(16) NOT NULL DEFAULT 'unconfigured',
	`last_synced_at` datetime(3),
	`last_error` text,
	`encrypted_roster_credential` text,
	`roster_access_token_expires_at` datetime(3),
	`roster_org_id` varchar(255),
	`roster_org_name` varchar(255),
	`roster_status` varchar(16) NOT NULL DEFAULT 'unconfigured',
	`roster_last_synced_at` datetime(3),
	`roster_last_attempted_at` datetime(3),
	`roster_last_error` text,
	`roster_last_counts` json,
	`education_enabled` boolean NOT NULL DEFAULT false,
	`shared_ipad_settings` json,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL
);
--> statement-breakpoint
CREATE TABLE `asm_device` (
	`organization_id` varchar(255) NOT NULL,
	`serial` varchar(255) NOT NULL,
	`asm_device_id` varchar(255),
	`model` varchar(255),
	`device_family` varchar(255),
	`os` varchar(255),
	`profile_status` varchar(16) NOT NULL DEFAULT 'unknown',
	`assigned_profile_uuid` varchar(255),
	`enrollment_state` varchar(16) NOT NULL DEFAULT 'UNASSIGNED',
	`assigned_server_id` varchar(255),
	`device_id` varchar(255),
	`last_seen_at` datetime(3),
	`raw` json,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT PRIMARY KEY(`organization_id`,`serial`)
);
--> statement-breakpoint
CREATE INDEX `asm_device_device_idx` ON `asm_device` (`device_id`);--> statement-breakpoint
ALTER TABLE `apple_school_manager` ADD CONSTRAINT `apple_school_manager_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `asm_device` ADD CONSTRAINT `asm_device_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `asm_device` ADD CONSTRAINT `asm_device_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE SET NULL;--> statement-breakpoint
