-- Store deployment warnings (SQLite).

ALTER TABLE deployments ADD COLUMN warnings TEXT NOT NULL DEFAULT '[]';
