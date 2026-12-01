CREATE TABLE `services_apns_identity_approval` (
	`license_id` text PRIMARY KEY,
	`approved_at` integer,
	`approved_by` text NOT NULL,
	`note` text,
	`revoked_at` integer,
	`created_at` integer NOT NULL,
	`updated_at` integer NOT NULL
);
--> statement-breakpoint
CREATE TABLE `services_apns_identity_rate_limit` (
	`key` text PRIMARY KEY,
	`window_start` integer NOT NULL,
	`count` integer NOT NULL,
	`updated_at` integer NOT NULL
);
--> statement-breakpoint
CREATE TABLE `services_apns_identity_request` (
	`id` text PRIMARY KEY,
	`license_id` text NOT NULL,
	`csr_sha256` text NOT NULL,
	`organization` text NOT NULL,
	`organizational_unit` text NOT NULL,
	`plist` text NOT NULL,
	`certificate_signing_request` text NOT NULL,
	`signature` text NOT NULL,
	`certificate_chain` text NOT NULL,
	`created_at` integer NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX `services_apns_identity_request_csr_unique` ON `services_apns_identity_request` (`license_id`,`csr_sha256`);--> statement-breakpoint
CREATE INDEX `services_apns_identity_request_license_idx` ON `services_apns_identity_request` (`license_id`,`created_at`);