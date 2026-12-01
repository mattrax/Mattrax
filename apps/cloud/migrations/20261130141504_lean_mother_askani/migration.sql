ALTER TABLE `member_scope_tag` DROP CONSTRAINT `member_scope_tag_tag_id_scope_tag_id_fkey`;--> statement-breakpoint
ALTER TABLE `scope_tag_assignment` DROP CONSTRAINT `scope_tag_assignment_tag_id_scope_tag_id_fkey`;--> statement-breakpoint
DROP TABLE `member_scope_tag`;--> statement-breakpoint
DROP TABLE `scope_tag`;--> statement-breakpoint
DROP TABLE `scope_tag_assignment`;--> statement-breakpoint
ALTER TABLE `account` DROP COLUMN `superadmin`;--> statement-breakpoint
ALTER TABLE `invitation` DROP COLUMN `scope_tag_ids`;