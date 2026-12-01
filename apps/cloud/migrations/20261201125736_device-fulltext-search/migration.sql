DROP PROCEDURE IF EXISTS `mattrax_assert_ngram_token_size`;
--> statement-breakpoint
CREATE PROCEDURE `mattrax_assert_ngram_token_size`()
BEGIN
  IF @@ngram_token_size <> 2 THEN
    SIGNAL SQLSTATE '45000'
      SET MESSAGE_TEXT = 'Mattrax device search requires ngram_token_size = 2';
  END IF;
END;
--> statement-breakpoint
CALL `mattrax_assert_ngram_token_size`();
--> statement-breakpoint
DROP PROCEDURE `mattrax_assert_ngram_token_size`;
--> statement-breakpoint
ALTER TABLE `device`
  ADD COLUMN `search_org` varchar(255);
--> statement-breakpoint
UPDATE `device`
  SET `search_org` = REGEXP_REPLACE(LOWER(`organization_id`), '[^a-z0-9]+', '');
--> statement-breakpoint
ALTER TABLE `device`
  ADD COLUMN `search_document` text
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
--> statement-breakpoint
CREATE FULLTEXT INDEX `device_search_document_fulltext`
  ON `device` (`search_org`, `search_document`)
  WITH PARSER ngram;
--> statement-breakpoint
CREATE TRIGGER `device_search_org_insert`
  BEFORE INSERT ON `device`
  FOR EACH ROW
  SET NEW.`search_org` = REGEXP_REPLACE(LOWER(NEW.`organization_id`), '[^a-z0-9]+', '');
--> statement-breakpoint
CREATE TRIGGER `device_search_org_update`
  BEFORE UPDATE ON `device`
  FOR EACH ROW
  SET NEW.`search_org` = REGEXP_REPLACE(LOWER(NEW.`organization_id`), '[^a-z0-9]+', '');
