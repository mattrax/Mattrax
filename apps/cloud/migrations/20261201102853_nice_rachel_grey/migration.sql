ALTER TABLE `policy` ADD `system_key` varchar(64);--> statement-breakpoint
CREATE UNIQUE INDEX `policy_organization_system_key_unique` ON `policy` (`organization_id`,`system_key`);
