-- Device substring search: resumable FULLTEXT setup.
--
-- MySQL DDL is not transactional, so every step is guarded by a stored
-- procedure that checks information_schema. Re-running a partially applied
-- migration skips completed steps instead of failing on a duplicate column.
-- A warning (not an error) is raised when ngram_token_size is not 2; the
-- runtime query additionally guards short terms with @@ngram_token_size, so
-- search stays correct and simply falls back to LIKE.
DROP PROCEDURE IF EXISTS `mattrax_assert_ngram_token_size`;
--> statement-breakpoint
CREATE PROCEDURE `mattrax_assert_ngram_token_size`()
BEGIN
  IF @@ngram_token_size <> 2 THEN
    SIGNAL SQLSTATE '01000'
      SET MESSAGE_TEXT = 'Mattrax device search expects ngram_token_size = 2; short terms fall back to LIKE';
  END IF;
END;
--> statement-breakpoint
CALL `mattrax_assert_ngram_token_size`();
--> statement-breakpoint
DROP PROCEDURE `mattrax_assert_ngram_token_size`;
--> statement-breakpoint
DROP PROCEDURE IF EXISTS `mattrax_add_device_search_org`;
--> statement-breakpoint
CREATE PROCEDURE `mattrax_add_device_search_org`()
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_schema = DATABASE() AND table_name = 'device' AND column_name = 'search_org'
  ) THEN
    ALTER TABLE `device` ADD COLUMN `search_org` varchar(255);
  END IF;
END;
--> statement-breakpoint
CALL `mattrax_add_device_search_org`();
--> statement-breakpoint
DROP PROCEDURE `mattrax_add_device_search_org`;
--> statement-breakpoint
-- Install the value-maintaining triggers before the rebuild/backfill window so
-- rows written during the migration never have a NULL tenant token.
DROP TRIGGER IF EXISTS `device_search_org_insert`;
--> statement-breakpoint
CREATE TRIGGER `device_search_org_insert`
  BEFORE INSERT ON `device`
  FOR EACH ROW
  SET NEW.`search_org` = REGEXP_REPLACE(LOWER(NEW.`organization_id`), '[^a-z0-9]+', '');
--> statement-breakpoint
DROP TRIGGER IF EXISTS `device_search_org_update`;
--> statement-breakpoint
CREATE TRIGGER `device_search_org_update`
  BEFORE UPDATE ON `device`
  FOR EACH ROW
BEGIN
  IF NOT (NEW.`organization_id` <=> OLD.`organization_id`) THEN
    SET NEW.`search_org` = REGEXP_REPLACE(LOWER(NEW.`organization_id`), '[^a-z0-9]+', '');
  END IF;
END;
--> statement-breakpoint
UPDATE `device`
  SET `search_org` = REGEXP_REPLACE(LOWER(`organization_id`), '[^a-z0-9]+', '');
--> statement-breakpoint
DROP PROCEDURE IF EXISTS `mattrax_require_device_search_org`;
--> statement-breakpoint
CREATE PROCEDURE `mattrax_require_device_search_org`()
BEGIN
  IF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_schema = DATABASE() AND table_name = 'device'
      AND column_name = 'search_org' AND is_nullable = 'YES'
  ) THEN
    ALTER TABLE `device` MODIFY COLUMN `search_org` varchar(255) NOT NULL;
  END IF;
END;
--> statement-breakpoint
CALL `mattrax_require_device_search_org`();
--> statement-breakpoint
DROP PROCEDURE `mattrax_require_device_search_org`;
--> statement-breakpoint
DROP PROCEDURE IF EXISTS `mattrax_add_device_search_document`;
--> statement-breakpoint
CREATE PROCEDURE `mattrax_add_device_search_document`()
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_schema = DATABASE() AND table_name = 'device' AND column_name = 'search_document'
  ) THEN
    ALTER TABLE `device`
      ADD COLUMN `search_document` mediumtext
      GENERATED ALWAYS AS (
        REGEXP_REPLACE(
          LOWER(CONCAT_WS(' ',
            `name`, `physical_name`, `serial`, `model`, `model_identifier`,
            `dm_identifier`, `asset_tag`, `notes`, `os_version`, `os_edition`,
            `os_build`
          )),
          '[^a-z0-9]+',
          ''
        )
      ) STORED;
  ELSEIF EXISTS (
    SELECT 1 FROM information_schema.columns
    WHERE table_schema = DATABASE() AND table_name = 'device'
      AND column_name = 'search_document' AND data_type <> 'mediumtext'
  ) THEN
    -- Upgrade a partially applied text column to mediumtext without truncating
    -- a maximum-length note (65,535 bytes) or the wider generated value.
    ALTER TABLE `device`
      MODIFY COLUMN `search_document` mediumtext
      GENERATED ALWAYS AS (
        REGEXP_REPLACE(
          LOWER(CONCAT_WS(' ',
            `name`, `physical_name`, `serial`, `model`, `model_identifier`,
            `dm_identifier`, `asset_tag`, `notes`, `os_version`, `os_edition`,
            `os_build`
          )),
          '[^a-z0-9]+',
          ''
        )
      ) STORED;
  END IF;
END;
--> statement-breakpoint
CALL `mattrax_add_device_search_document`();
--> statement-breakpoint
DROP PROCEDURE `mattrax_add_device_search_document`;
--> statement-breakpoint
DROP PROCEDURE IF EXISTS `mattrax_add_device_search_index`;
--> statement-breakpoint
CREATE PROCEDURE `mattrax_add_device_search_index`()
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM information_schema.statistics
    WHERE table_schema = DATABASE() AND table_name = 'device'
      AND index_name = 'device_search_document_fulltext'
  ) THEN
    CREATE FULLTEXT INDEX `device_search_document_fulltext`
      ON `device` (`search_org`, `search_document`)
      WITH PARSER ngram;
  END IF;
END;
--> statement-breakpoint
CALL `mattrax_add_device_search_index`();
--> statement-breakpoint
DROP PROCEDURE `mattrax_add_device_search_index`;
