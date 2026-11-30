CREATE TABLE `services_deployment_identity` (
	`id` text PRIMARY KEY,
	`license_id` text NOT NULL,
	`public_key` text NOT NULL,
	`fingerprint` text NOT NULL,
	`algorithm` text DEFAULT 'Ed25519' NOT NULL,
	`created_at` integer NOT NULL,
	`updated_at` integer NOT NULL,
	`rotated_at` integer,
	`revoked_at` integer,
	`last_seen_at` integer
);
--> statement-breakpoint
CREATE UNIQUE INDEX `services_deployment_identity_license_fingerprint_unique` ON `services_deployment_identity` (`license_id`,`fingerprint`);--> statement-breakpoint
CREATE INDEX `services_deployment_identity_license_idx` ON `services_deployment_identity` (`license_id`,`created_at`);--> statement-breakpoint
CREATE INDEX `services_deployment_identity_revoked_idx` ON `services_deployment_identity` (`revoked_at`);