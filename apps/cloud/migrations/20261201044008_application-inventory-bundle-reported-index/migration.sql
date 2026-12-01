CREATE INDEX `device_application_organization_bundle_reported_idx` ON `device_application` (`organization_id`,`bundle_id`,`last_reported_at`);--> statement-breakpoint
DROP INDEX `device_application_organization_idx` ON `device_application`;
