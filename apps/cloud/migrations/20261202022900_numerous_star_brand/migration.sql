CREATE TABLE `security_agent_product` (
	`device_id` varchar(255) NOT NULL,
	`organization_id` varchar(255) NOT NULL,
	`product_id` varchar(80) NOT NULL,
	`catalogue_product_id` varchar(64),
	`name` varchar(255) NOT NULL,
	`vendor` varchar(255),
	`bundle_id` varchar(255),
	`executable` varchar(255),
	`version` varchar(255),
	`installed` boolean NOT NULL,
	`running` boolean NOT NULL,
	`team_id` varchar(64),
	`signature` varchar(16) NOT NULL DEFAULT 'unknown',
	`last_seen_at` datetime(3) NOT NULL,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT PRIMARY KEY(`device_id`,`product_id`)
);
--> statement-breakpoint
ALTER TABLE `security_agent_product` ADD CONSTRAINT `security_agent_product_device_id_device_id_fkey` FOREIGN KEY (`device_id`) REFERENCES `device`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `security_agent_product` ADD CONSTRAINT `security_agent_product_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `device` ADD `endpoint_security_signature` varchar(16);--> statement-breakpoint
ALTER TABLE `security_agent` ADD `catalogue_product_id` varchar(64);--> statement-breakpoint
ALTER TABLE `security_agent` ADD `signature` varchar(16) DEFAULT 'unknown' NOT NULL;--> statement-breakpoint
CREATE INDEX `security_agent_product_organization_idx` ON `security_agent_product` (`organization_id`,`product_id`);