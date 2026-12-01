ALTER TABLE `policy` ADD `system_key` varchar(64);--> statement-breakpoint
CREATE UNIQUE INDEX `policy_organization_system_key_unique` ON `policy` (`organization_id`,`system_key`);--> statement-breakpoint
-- Move the tenant-wide OS rules into a default system policy so the settings
-- page keeps working and per-device compliance can follow policy assignment.
INSERT INTO `policy` (`id`, `organization_id`, `name`, `notes`, `priority`, `system_key`, `enabled`, `created_at`, `updated_at`)
SELECT CONCAT('pl_osupdates_', REPLACE(UUID(), '-', '')), `organization_id`, 'OS updates', 'Edited by Settings → OS updates.', 0, 'os-updates', TRUE, MIN(`updated_at`), MAX(`updated_at`)
FROM `tenant_os_policy`
GROUP BY `organization_id`;
--> statement-breakpoint
INSERT INTO `configuration` (`kind`, `policy_id`, `scope`, `data`, `hash`)
SELECT
  CASE `tenant_os_policy`.`platform`
    WHEN 'macos' THEN 'mttx.apple.osUpdate.macos'
    WHEN 'ios' THEN 'mttx.apple.osUpdate.ios'
    WHEN 'ipados' THEN 'mttx.apple.osUpdate.ipados'
    WHEN 'windows' THEN 'mttx.windows.osUpdate'
    WHEN 'android' THEN 'mttx.android.osUpdate'
  END,
  `policy`.`id`,
  'device',
  JSON_OBJECT('minimumVersion', `tenant_os_policy`.`minimum_version`, 'enforcement', `tenant_os_policy`.`enforcement`, 'deferralDays', `tenant_os_policy`.`deferral_days`),
  UPPER(SHA2(JSON_OBJECT('minimumVersion', `tenant_os_policy`.`minimum_version`, 'enforcement', `tenant_os_policy`.`enforcement`, 'deferralDays', `tenant_os_policy`.`deferral_days`), 256))
FROM `tenant_os_policy`
JOIN `policy` ON `policy`.`organization_id` = `tenant_os_policy`.`organization_id` AND `policy`.`system_key` = 'os-updates';
