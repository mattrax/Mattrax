CREATE TABLE `catalogue_feed_run` (
	`id` varchar(255) PRIMARY KEY,
	`source` varchar(32) NOT NULL,
	`status` varchar(16) NOT NULL,
	`started_at` datetime(3) NOT NULL,
	`finished_at` datetime(3),
	`titles_seen` int NOT NULL DEFAULT 0,
	`releases_seen` int NOT NULL DEFAULT 0,
	`failures` int NOT NULL DEFAULT 0,
	`revision` varchar(64),
	`error` varchar(255),
	`created_at` datetime(3) NOT NULL
);
--> statement-breakpoint
CREATE TABLE `catalogue_release` (
	`id` varchar(255) PRIMARY KEY,
	`title_id` varchar(128) NOT NULL,
	`method_id` varchar(64) NOT NULL,
	`source` varchar(32) NOT NULL,
	`cask_token` varchar(128) NOT NULL,
	`version` varchar(128) NOT NULL,
	`download_url` text NOT NULL,
	`sha256` varchar(64),
	`bundle_id` varchar(255) NOT NULL,
	`min_os_version` varchar(32),
	`signing_team_id` varchar(32),
	`signing_team_id_source` text,
	`artifact` varchar(16) NOT NULL,
	`auto_updates` boolean NOT NULL DEFAULT false,
	`deprecated` boolean NOT NULL DEFAULT false,
	`disabled` boolean NOT NULL DEFAULT false,
	`deprecation_reason` text,
	`uninstall` json,
	`release_notes_url` text,
	`homepage` text,
	`source_revision` varchar(64),
	`first_seen_at` datetime(3) NOT NULL,
	`last_seen_at` datetime(3) NOT NULL,
	`missing_at` datetime(3),
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	CONSTRAINT `catalogue_release_version_unique` UNIQUE INDEX(`title_id`,`method_id`,`version`)
);

--> statement-breakpoint
CREATE INDEX `catalogue_feed_run_source_started_idx` ON `catalogue_feed_run` (`source`,`started_at`);--> statement-breakpoint
CREATE INDEX `catalogue_release_source_last_seen_idx` ON `catalogue_release` (`source`,`last_seen_at`);
