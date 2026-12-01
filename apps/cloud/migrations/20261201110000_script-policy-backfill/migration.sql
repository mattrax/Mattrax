-- One-way cut-over: direct script assignments become per-script policies.
-- Deterministic ids and INSERT IGNORE make a re-run harmless; the shim rows
-- are removed only after their edges exist.
INSERT IGNORE INTO `policy` (`id`, `organization_id`, `name`, `notes`, `priority`, `system_key`, `enabled`, `created_at`, `updated_at`)
SELECT CONCAT('pl_script_', `script`.`id`), `script`.`organization_id`, `script`.`name`, 'Migrated from a direct script assignment.', 0, CONCAT('script:', `script`.`id`), TRUE, MIN(`script_assignment`.`created_at`), MAX(`script_assignment`.`created_at`)
FROM `script`
JOIN `script_assignment` ON `script_assignment`.`script_id` = `script`.`id`
GROUP BY `script`.`id`, `script`.`organization_id`, `script`.`name`;
--> statement-breakpoint
INSERT INTO `configuration` (`kind`, `policy_id`, `scope`, `data`, `hash`)
SELECT CONCAT('mttx.apple.script.', `script`.`id`), CONCAT('pl_script_', `script`.`id`), 'device', '{}', LOWER(SHA2('{}', 256))
FROM `script`
WHERE EXISTS (SELECT 1 FROM `script_assignment` WHERE `script_assignment`.`script_id` = `script`.`id`)
ON DUPLICATE KEY UPDATE `data` = VALUES(`data`), `hash` = VALUES(`hash`), `scope` = VALUES(`scope`);
--> statement-breakpoint
INSERT IGNORE INTO `device_policy` (`device_id`, `policy_id`, `mode`)
SELECT `script_assignment`.`target_id`, CONCAT('pl_script_', `script_assignment`.`script_id`), 'include'
FROM `script_assignment`
JOIN `device` ON `device`.`id` = `script_assignment`.`target_id` AND `device`.`organization_id` = `script_assignment`.`organization_id`
WHERE `script_assignment`.`target_type` = 'device';
--> statement-breakpoint
INSERT IGNORE INTO `group_policy` (`group_id`, `policy_id`, `mode`)
SELECT `script_assignment`.`target_id`, CONCAT('pl_script_', `script_assignment`.`script_id`), 'include'
FROM `script_assignment`
JOIN `enterprise_group` ON `enterprise_group`.`id` = `script_assignment`.`target_id` AND `enterprise_group`.`organization_id` = `script_assignment`.`organization_id`
WHERE `script_assignment`.`target_type` = 'group';
--> statement-breakpoint
DELETE FROM `script_assignment`;
