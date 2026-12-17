-- Versioned secrets (MySQL).
CREATE TABLE secret_versions (
  tenant_id  VARCHAR(64) NOT NULL,
  name       VARCHAR(255) NOT NULL,
  version    INT NOT NULL,
  envelope   LONGBLOB NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  deleted_at VARCHAR(40) NULL,
  PRIMARY KEY (tenant_id, name, version),
  CONSTRAINT fk_secret_versions_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

INSERT INTO secret_versions (tenant_id, name, version, envelope, created_at, deleted_at)
SELECT tenant_id, name, 1, envelope, created_at, NULL FROM secrets;

CREATE TABLE deployment_secret_refs (
  tenant_id  VARCHAR(64) NOT NULL,
  deployment INT NOT NULL,
  name       VARCHAR(255) NOT NULL,
  version    INT NOT NULL,
  PRIMARY KEY (tenant_id, deployment, name),
  CONSTRAINT fk_deployment_secret_refs_deployment
    FOREIGN KEY (tenant_id, deployment) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

INSERT INTO deployment_secret_refs (tenant_id, deployment, name, version)
SELECT tenant_id, version, name, 1 FROM deployment_secrets;

DROP TABLE deployment_secrets;
DROP TABLE secrets;
