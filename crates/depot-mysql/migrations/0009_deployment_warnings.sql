-- Store deployment warnings (MySQL 8).

ALTER TABLE deployments ADD COLUMN warnings LONGTEXT NULL AFTER approved_by;
