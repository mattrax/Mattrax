CREATE TABLE `autopilot_sync` (
	`organization_id` varchar(255) PRIMARY KEY,
	`next_link` text NOT NULL,
	`started_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	`synced` int NOT NULL DEFAULT 0,
	`linked` int NOT NULL DEFAULT 0,
	`pages` int NOT NULL DEFAULT 0
);
--> statement-breakpoint
ALTER TABLE `autopilot_sync` ADD CONSTRAINT `autopilot_sync_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE;--> statement-breakpoint
ALTER TABLE `apple_business_manager` ADD `sync_checkpoint` json;--> statement-breakpoint
ALTER TABLE `vpp_token` ADD `sync_checkpoint` json;