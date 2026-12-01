ALTER TABLE `audit_log` ADD `coalesce_key` varchar(64);--> statement-breakpoint
CREATE UNIQUE INDEX `audit_log_coalesce_key_unique` ON `audit_log` (`coalesce_key`);