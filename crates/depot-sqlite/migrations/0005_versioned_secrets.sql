-- Versioned secrets (SQLite).
CREATE TABLE secret_versions (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  name       TEXT NOT NULL,
  version    INTEGER NOT NULL,
  envelope   BLOB NOT NULL,
  created_at TEXT NOT NULL,
  deleted_at TEXT NULL,
  PRIMARY KEY (tenant_id, name, version)
);

INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at)
SELECT tenant_id, name, 1, envelope, created_at, NULL FROM secrets;

CREATE TABLE deployment_secret_refs (
  tenant_id  TEXT NOT NULL,
  deployment INTEGER NOT NULL,
  name       TEXT NOT NULL,
  version    INTEGER NOT NULL,
  PRIMARY KEY (tenant_id, deployment, name),
  FOREIGN KEY (tenant_id, deployment) REFERENCES deployments(tenant_id, version)
);

INSERT INTO deployment_secret_refs (tenant_id, deployment, name, version)
SELECT tenant_id, version, name, 1 FROM deployment_secrets;

DROP TABLE deployment_secrets;
DROP TABLE secrets;
