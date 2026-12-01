CREATE TABLE `user_vpp_assignment` (
	`organization_id` varchar(255) NOT NULL,
	`user_id` varchar(255) NOT NULL,
	`adam_id` varchar(32) NOT NULL,
	`client_user_id` varchar(320) NOT NULL,
	`pricing_param` varchar(255),
	`state` varchar(16) NOT NULL DEFAULT 'assigned',
	`event_id` varchar(255),
	`last_error` text,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT PRIMARY KEY(`organization_id`,`user_id`,`adam_id`),
	CONSTRAINT `user_vpp_assignment_apple_account_unique` UNIQUE INDEX(`organization_id`,`adam_id`,`client_user_id`),
	CONSTRAINT `user_vpp_assignment_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE,
	CONSTRAINT `user_vpp_assignment_user_id_user_id_fkey` FOREIGN KEY (`user_id`) REFERENCES `user`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `user_vpp_assignment_asset_idx` ON `user_vpp_assignment` (`organization_id`,`adam_id`);