CREATE TABLE `services_deployment_license` (
	`id` text PRIMARY KEY,
	`name` text NOT NULL,
	`license_key_hash` text NOT NULL,
	`license_key_prefix` text NOT NULL,
	`origin` text,
	`contact_email` text,
	`stripe_customer_id` text,
	`stripe_subscription_id` text,
	`plan` text DEFAULT 'device' NOT NULL,
	`status` text,
	`device_count` integer DEFAULT 0 NOT NULL,
	`tenant_count` integer DEFAULT 0 NOT NULL,
	`period_end` integer,
	`cancel_at_period_end` integer DEFAULT false NOT NULL,
	`last_seen_at` integer,
	`created_at` integer NOT NULL,
	`updated_at` integer NOT NULL
);
--> statement-breakpoint
CREATE TABLE `services_stripe_event` (
	`id` text PRIMARY KEY,
	`type` text NOT NULL,
	`tenant_id` text,
	`license_id` text,
	`received_at` integer NOT NULL
);
--> statement-breakpoint
CREATE TABLE `services_subscription` (
	`id` text PRIMARY KEY,
	`plan` text NOT NULL,
	`tenant_id` text NOT NULL,
	`stripe_customer_id` text,
	`stripe_subscription_id` text,
	`status` text NOT NULL,
	`entitlement_revision` integer DEFAULT 0 NOT NULL,
	`period_start` integer,
	`period_end` integer,
	`cancel_at_period_end` integer,
	`created_at` integer NOT NULL,
	`updated_at` integer NOT NULL
);
--> statement-breakpoint
CREATE TABLE `services_tenant` (
	`id` text PRIMARY KEY,
	`name` text NOT NULL,
	`stripe_customer_id` text,
	`entitlement_synced_at` integer,
	`created_at` integer NOT NULL,
	`updated_at` integer NOT NULL
);
--> statement-breakpoint
CREATE TABLE `services_tenant_usage` (
	`tenant_id` text PRIMARY KEY,
	`billable_devices` integer DEFAULT 0 NOT NULL,
	`devices_used` integer DEFAULT 0 NOT NULL,
	`tenant_count` integer DEFAULT 0 NOT NULL,
	`reported_at` integer NOT NULL
);
--> statement-breakpoint
CREATE UNIQUE INDEX `services_deployment_license_key_unique` ON `services_deployment_license` (`license_key_hash`);--> statement-breakpoint
CREATE UNIQUE INDEX `services_deployment_license_customer_unique` ON `services_deployment_license` (`stripe_customer_id`);--> statement-breakpoint
CREATE INDEX `services_stripe_event_received_at_idx` ON `services_stripe_event` (`received_at`);--> statement-breakpoint
CREATE UNIQUE INDEX `services_subscription_tenant_unique` ON `services_subscription` (`tenant_id`);--> statement-breakpoint
CREATE UNIQUE INDEX `services_subscription_stripe_unique` ON `services_subscription` (`stripe_subscription_id`);--> statement-breakpoint
CREATE UNIQUE INDEX `services_tenant_customer_unique` ON `services_tenant` (`stripe_customer_id`);