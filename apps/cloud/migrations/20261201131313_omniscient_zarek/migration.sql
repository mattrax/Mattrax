SET @mattrax_sql = (
  SELECT IF(
    COUNT(*) = 0,
    'ALTER TABLE `policy` ADD `system_key` varchar(64)',
    'SELECT 1'
  )
  FROM information_schema.columns
  WHERE table_schema = DATABASE()
    AND table_name = 'policy'
    AND column_name = 'system_key'
);--> statement-breakpoint
PREPARE mattrax_stmt FROM @mattrax_sql;--> statement-breakpoint
EXECUTE mattrax_stmt;--> statement-breakpoint
DEALLOCATE PREPARE mattrax_stmt;--> statement-breakpoint
SET @mattrax_sql = (
  SELECT IF(
    COUNT(*) = 0,
    'CREATE UNIQUE INDEX `policy_organization_system_key_unique` ON `policy` (`organization_id`,`system_key`)',
    'SELECT 1'
  )
  FROM information_schema.statistics
  WHERE table_schema = DATABASE()
    AND table_name = 'policy'
    AND index_name = 'policy_organization_system_key_unique'
);--> statement-breakpoint
PREPARE mattrax_stmt FROM @mattrax_sql;--> statement-breakpoint
EXECUTE mattrax_stmt;--> statement-breakpoint
DEALLOCATE PREPARE mattrax_stmt;--> statement-breakpoint
SET @mattrax_sql = (
  SELECT IF(
    COUNT(*) = 0,
    'SELECT 1',
    'DROP INDEX `policy_organization_id_idx` ON `policy`'
  )
  FROM information_schema.statistics
  WHERE table_schema = DATABASE()
    AND table_name = 'policy'
    AND index_name = 'policy_organization_id_idx'
);--> statement-breakpoint
PREPARE mattrax_stmt FROM @mattrax_sql;--> statement-breakpoint
EXECUTE mattrax_stmt;--> statement-breakpoint
DEALLOCATE PREPARE mattrax_stmt;
