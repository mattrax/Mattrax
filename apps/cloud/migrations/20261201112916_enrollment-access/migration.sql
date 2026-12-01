ALTER TABLE `enterprise_enrollment` ADD `enrollment_access` varchar(16);
--> statement-breakpoint
UPDATE `enterprise_enrollment` SET `enrollment_access` = 'open' WHERE `enrollment_access` IS NULL;
--> statement-breakpoint
ALTER TABLE `enterprise_enrollment` MODIFY `enrollment_access` varchar(16) NOT NULL DEFAULT 'account';
--> statement-breakpoint
ALTER TABLE `enterprise_enrollment` ADD `directory_enrollment_enabled` boolean DEFAULT true NOT NULL;
