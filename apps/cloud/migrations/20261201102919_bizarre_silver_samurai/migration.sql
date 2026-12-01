CREATE TABLE `account_sidebar_preference` (
	`id` varchar(255) PRIMARY KEY,
	`account_id` varchar(255) NOT NULL,
	`organization_id` varchar(255) NOT NULL,
	`order` json NOT NULL,
	`pinned` json NOT NULL,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `account_sidebar_preference_member_unique` UNIQUE INDEX(`account_id`,`organization_id`),
	CONSTRAINT `account_sidebar_preference_account_id_account_id_fkey` FOREIGN KEY (`account_id`) REFERENCES `account`(`id`) ON DELETE CASCADE,
	CONSTRAINT `account_sidebar_preference_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `account_sidebar_preference_organization_idx` ON `account_sidebar_preference` (`organization_id`);