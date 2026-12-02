ALTER TABLE `application_installer` ADD `windows_kind` varchar(16);--> statement-breakpoint
ALTER TABLE `application_installer` ADD `install_command` text;--> statement-breakpoint
ALTER TABLE `application_installer` ADD `uninstall_command` text;--> statement-breakpoint
ALTER TABLE `application_installer` ADD `install_context` varchar(16);--> statement-breakpoint
ALTER TABLE `application_installer` ADD `detection_rules` json;--> statement-breakpoint
ALTER TABLE `application_installer` ADD `dependencies` json;--> statement-breakpoint
ALTER TABLE `application_installer` ADD `success_return_codes` json;--> statement-breakpoint
ALTER TABLE `application_uninstall` ADD `verification` varchar(16) DEFAULT 'inventory' NOT NULL;
