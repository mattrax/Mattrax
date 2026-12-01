ALTER TABLE `script` MODIFY COLUMN `language` varchar(16) NOT NULL;--> statement-breakpoint
ALTER TABLE `script` ADD `compiled_body` text;