-- The merge snapshot joined the Entra tables but its SQL was a no-op. These
-- columns are part of that snapshot and must exist before the code queries
-- them, so this follow-up migration adds them for every deployment.
ALTER TABLE `entra_compliance_config` ADD `rules` json;--> statement-breakpoint
ALTER TABLE `entra_compliance_config` ADD `windows_graph_acknowledged` boolean NOT NULL DEFAULT false;--> statement-breakpoint
ALTER TABLE `entra_compliance_device` ADD `rule_non_compliant_since` json;--> statement-breakpoint
ALTER TABLE `entra_compliance_device` ADD `last_graph_state` varchar(16);--> statement-breakpoint
ALTER TABLE `entra_compliance_device` ADD `last_webhook_state` varchar(16);