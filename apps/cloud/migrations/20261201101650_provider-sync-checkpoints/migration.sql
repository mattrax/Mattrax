CREATE TABLE `autopilot_sync` (
	`organization_id` varchar(255) PRIMARY KEY,
	`next_link` text NOT NULL,
	`started_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `autopilot_sync_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`)
);
--> statement-breakpoint
ALTER TABLE `apple_business_manager` ADD `sync_checkpoint` json;--> statement-breakpoint
ALTER TABLE `vpp_token` ADD `sync_checkpoint` json;