CREATE TABLE `tenant_job` (
	`id` varchar(255) PRIMARY KEY,
	`organization_id` varchar(255) NOT NULL,
	`kind` varchar(16) NOT NULL,
	`status` varchar(16) NOT NULL DEFAULT 'queued',
	`attempts` int NOT NULL DEFAULT 0,
	`input` json,
	`cursor` json,
	`progress` json,
	`result` json,
	`last_error` text,
	`next_attempt_at` datetime(3) NOT NULL,
	`requested_by_account_id` varchar(255),
	`artifact_key` text,
	`subject_id` varchar(255),
	`created_at` datetime(3) NOT NULL,
	`started_at` datetime(3),
	`completed_at` datetime(3),
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `tenant_job_organization_id_organization_id_fkey` FOREIGN KEY (`organization_id`) REFERENCES `organization`(`id`) ON DELETE CASCADE
);
--> statement-breakpoint
CREATE INDEX `tenant_job_organization_created_idx` ON `tenant_job` (`organization_id`,`created_at`);--> statement-breakpoint
CREATE INDEX `tenant_job_status_next_attempt_idx` ON `tenant_job` (`status`,`next_attempt_at`);