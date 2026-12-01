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
    `legacy`.`organization_id`,
    CASE `legacy`.`platform`
      WHEN 'macos' THEN 'mttx.apple.osUpdate.macos'
      WHEN 'ios' THEN 'mttx.apple.osUpdate.ios'
      WHEN 'ipados' THEN 'mttx.apple.osUpdate.ipados'
      WHEN 'windows' THEN 'mttx.windows.osUpdate'
      WHEN 'android' THEN 'mttx.android.osUpdate'
    END AS `kind`,
    CONCAT(
      '{"minimumVersion":',
      IF(`legacy`.`minimum_version` IS NULL, 'null', JSON_QUOTE(`legacy`.`minimum_version`)),
      ',"enforcement":', JSON_QUOTE(`legacy`.`enforcement`),
      ',"deferralDays":', `legacy`.`deferral_days`,
      ',"savedAtMs":', CAST(TIMESTAMPDIFF(SECOND, '1970-01-01 00:00:00', `legacy`.`updated_at`) AS UNSIGNED) * 1000,
      '}'
    ) AS `canonical`
  FROM (
    SELECT
      `tenant_os_policy`.`organization_id`,
      `tenant_os_policy`.`platform`,
      CASE
        WHEN `tenant_os_policy`.`minimum_version` IS NOT NULL
          AND `tenant_os_policy`.`minimum_version` REGEXP '^[0-9]+(\\.[0-9]+)*$'
        THEN `tenant_os_policy`.`minimum_version`
        ELSE NULL
      END AS `minimum_version`,
      CASE
        WHEN `tenant_os_policy`.`enforcement` NOT IN ('off', 'warn', 'enforce') THEN 'off'
        WHEN `tenant_os_policy`.`enforcement` <> 'off'
          AND NOT (
            `tenant_os_policy`.`minimum_version` IS NOT NULL
            AND `tenant_os_policy`.`minimum_version` REGEXP '^[0-9]+(\\.[0-9]+)*$'
          )
        THEN 'off'
        ELSE `tenant_os_policy`.`enforcement`
      END AS `enforcement`,
      LEAST(GREATEST(`tenant_os_policy`.`deferral_days`, 0), 365) AS `deferral_days`,
      `tenant_os_policy`.`updated_at`
    FROM `tenant_os_policy`
  ) AS `legacy`
) AS `rules`
JOIN `policy` ON `policy`.`organization_id` = `rules`.`organization_id` AND `policy`.`system_key` = 'os-updates'
ON DUPLICATE KEY UPDATE `data` = VALUES(`data`), `hash` = VALUES(`hash`), `scope` = VALUES(`scope`);
--> statement-breakpoint
DELETE FROM `tenant_os_policy`
WHERE `organization_id` IN (
  SELECT `organization_id` FROM `policy` WHERE `system_key` = 'os-updates'
);
