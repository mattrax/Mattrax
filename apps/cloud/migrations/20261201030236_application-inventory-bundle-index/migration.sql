CREATE INDEX `device_application_organization_bundle_idx` ON `device_application` (`organization_id`,`bundle_id`);--> statement-breakpoint
DROP INDEX `device_application_organization_idx` ON `device_application`;
