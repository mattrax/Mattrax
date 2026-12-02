ALTER TABLE `application_usage_daily` ADD `platform` varchar(16) DEFAULT 'apple' NOT NULL;--> statement-breakpoint
UPDATE `application_usage_daily` u JOIN `device` d ON d.`id` = u.`device_id` SET u.`platform` = d.`proto`;--> statement-breakpoint
ALTER TABLE `windows_update_policy` ADD `quality_grace_days` int DEFAULT 0 NOT NULL;--> statement-breakpoint
ALTER TABLE `windows_update_policy` ADD `feature_grace_days` int DEFAULT 0 NOT NULL;--> statement-breakpoint
CREATE INDEX `application_usage_org_device_day_idx` ON `application_usage_daily` (`organization_id`,`device_id`,`day`);