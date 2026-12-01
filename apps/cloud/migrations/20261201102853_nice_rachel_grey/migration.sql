ALTER TABLE `policy` ADD `system_key` varchar(64);--> statement-breakpoint
CREATE UNIQUE INDEX `policy_organization_system_key_unique` ON `policy` (`organization_id`,`system_key`);--> statement-breakpoint
-- One-way cut-over: tenant-wide OS rules become the product-owned default
-- policy. Deterministic ids and INSERT IGNORE/upsert make a re-run harmless.
INSERT IGNORE INTO `policy` (`id`, `organization_id`, `name`, `notes`, `priority`, `system_key`, `enabled`, `created_at`, `updated_at`)
SELECT CONCAT('pl_osupdates_', `organization_id`), `organization_id`, 'OS updates', 'Edited by Settings → OS updates.', -1000, 'os-updates', TRUE, MIN(`updated_at`), MAX(`updated_at`)
FROM `tenant_os_policy`
GROUP BY `organization_id`;
--> statement-breakpoint
INSERT INTO `configuration` (`kind`, `policy_id`, `scope`, `data`, `hash`)
SELECT `rules`.`kind`, `policy`.`id`, 'device', `rules`.`canonical`, LOWER(SHA2(`rules`.`canonical`, 256))
FROM (
  SELECT
    `tenant_os_policy`.`organization_id`,
    CASE `tenant_os_policy`.`platform`
      WHEN 'macos' THEN 'mttx.apple.osUpdate.macos'
      WHEN 'ios' THEN 'mttx.apple.osUpdate.ios'
      WHEN 'ipados' THEN 'mttx.apple.osUpdate.ipados'
      WHEN 'windows' THEN 'mttx.windows.osUpdate'
      WHEN 'android' THEN 'mttx.android.osUpdate'
    END AS `kind`,
    CONCAT(
      '{"minimumVersion":',
      IF(`tenant_os_policy`.`minimum_version` IS NULL, 'null', JSON_QUOTE(`tenant_os_policy`.`minimum_version`)),
      ',"enforcement":', JSON_QUOTE(`tenant_os_policy`.`enforcement`),
      ',"deferralDays":', `tenant_os_policy`.`deferral_days`,
      ',"savedAtMs":', CAST(UNIX_TIMESTAMP(`tenant_os_policy`.`updated_at`) * 1000 AS UNSIGNED),
      '}'
    ) AS `canonical`
  FROM `tenant_os_policy`
) AS `rules`
JOIN `policy` ON `policy`.`organization_id` = `rules`.`organization_id` AND `policy`.`system_key` = 'os-updates'
ON DUPLICATE KEY UPDATE `data` = VALUES(`data`), `hash` = VALUES(`hash`), `scope` = VALUES(`scope`);
