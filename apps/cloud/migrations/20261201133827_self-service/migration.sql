ALTER TABLE `application` ADD `self_service` boolean DEFAULT false NOT NULL;--> statement-breakpoint
ALTER TABLE `application` ADD `self_service_category` varchar(255);--> statement-breakpoint
ALTER TABLE `organization` ADD `self_service_enabled` boolean DEFAULT false NOT NULL;--> statement-breakpoint
ALTER TABLE `organization` ADD `self_service_intro` text;--> statement-breakpoint
ALTER TABLE `organization` ADD `self_service_support_url` varchar(255);--> statement-breakpoint
ALTER TABLE `organization` ADD `self_service_links` json;--> statement-breakpoint
ALTER TABLE `script` ADD `self_service` boolean DEFAULT false NOT NULL;--> statement-breakpoint
ALTER TABLE `script` ADD `self_service_category` varchar(255);