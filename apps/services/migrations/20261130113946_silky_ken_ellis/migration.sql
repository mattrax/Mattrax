ALTER TABLE `services_apns_identity_approval` ADD `revoked_by` text;--> statement-breakpoint
ALTER TABLE `services_apns_identity_approval` ADD `revoked_note` text;--> statement-breakpoint
ALTER TABLE `services_apns_identity_request` ADD `vendor_certificate_sha256` text;--> statement-breakpoint
ALTER TABLE `services_apns_identity_request` ADD `vendor_certificate_not_after` integer;--> statement-breakpoint
ALTER TABLE `services_apns_identity_request` ADD `updated_at` integer;