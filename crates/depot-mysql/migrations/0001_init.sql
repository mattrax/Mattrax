-- Initial Mattrax metadata schema (MySQL 8).

CREATE TABLE IF NOT EXISTS tenants (
  id                VARCHAR(64) NOT NULL,
  name              VARCHAR(255) NOT NULL,
  latest_version    INT NOT NULL DEFAULT 0,
  active_version    INT NULL,
  created_at        VARCHAR(40) NOT NULL,
  deleted_at        VARCHAR(40) NULL,
  purge_started_at  VARCHAR(40) NULL,
  PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS deployments (
  tenant_id     VARCHAR(64) NOT NULL,
  version       INT NOT NULL,
  base_version  INT NULL,
  status        VARCHAR(16) NOT NULL,
  config_sha256 VARCHAR(64) NOT NULL,
  message       TEXT NULL,
  created_at    VARCHAR(40) NOT NULL,
  created_by    TEXT NOT NULL,
  approved_at   VARCHAR(40) NULL,
  approved_by   TEXT NULL,
  PRIMARY KEY (tenant_id, version),
  CONSTRAINT chk_deployments_status CHECK (status IN ('pending', 'approved')),
  CONSTRAINT fk_deployments_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS deployment_accounts (
  tenant_id VARCHAR(64) NOT NULL,
  version   INT NOT NULL,
  email     VARCHAR(320) NOT NULL,
  PRIMARY KEY (tenant_id, version, email),
  CONSTRAINT fk_deployment_accounts_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS tenant_accounts (
  tenant_id VARCHAR(64) NOT NULL,
  email     VARCHAR(320) NOT NULL,
  PRIMARY KEY (tenant_id, email),
  CONSTRAINT fk_tenant_accounts_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_tenant_accounts_email (email)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS secrets (
  tenant_id  VARCHAR(64) NOT NULL,
  name       VARCHAR(255) NOT NULL,
  envelope   LONGBLOB NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  updated_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, name),
  CONSTRAINT fk_secrets_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS deployment_secrets (
  tenant_id VARCHAR(64) NOT NULL,
  version   INT NOT NULL,
  name      VARCHAR(255) NOT NULL,
  envelope  LONGBLOB NOT NULL,
  PRIMARY KEY (tenant_id, version, name),
  CONSTRAINT fk_deployment_secrets_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS files (
  tenant_id  VARCHAR(64) NOT NULL,
  sha256     VARCHAR(64) NOT NULL,
  size       BIGINT NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, sha256),
  CONSTRAINT fk_files_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS deployment_files (
  tenant_id VARCHAR(64) NOT NULL,
  version   INT NOT NULL,
  sha256    VARCHAR(64) NOT NULL,
  PRIMARY KEY (tenant_id, version, sha256),
  CONSTRAINT fk_deployment_files_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version),
  CONSTRAINT fk_deployment_files_file
    FOREIGN KEY (tenant_id, sha256) REFERENCES files (tenant_id, sha256)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS logins (
  id         VARCHAR(64) NOT NULL,
  email      VARCHAR(320) NOT NULL,
  code_hmac  BLOB NOT NULL,
  attempts   INT NOT NULL DEFAULT 0,
  created_at VARCHAR(40) NOT NULL,
  expires_at VARCHAR(40) NOT NULL,
  used_at    VARCHAR(40) NULL,
  PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS sessions (
  id         VARCHAR(64) NOT NULL,
  email      VARCHAR(320) NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  expires_at VARCHAR(40) NOT NULL,
  revoked_at VARCHAR(40) NULL,
  PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS refresh_tokens (
  id            VARCHAR(64) NOT NULL,
  session_id    VARCHAR(64) NOT NULL,
  secret_sha256 BLOB NOT NULL,
  created_at    VARCHAR(40) NOT NULL,
  expires_at    VARCHAR(40) NOT NULL,
  used_at       VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_refresh_tokens_session FOREIGN KEY (session_id) REFERENCES sessions (id),
  INDEX idx_refresh_tokens_session_id (session_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS api_tokens (
  id            VARCHAR(64) NOT NULL,
  kind          VARCHAR(16) NOT NULL,
  email         VARCHAR(320) NOT NULL,
  session_id    VARCHAR(64) NULL,
  name          VARCHAR(255) NULL,
  secret_sha256 BLOB NOT NULL,
  created_at    VARCHAR(40) NOT NULL,
  expires_at    VARCHAR(40) NOT NULL,
  last_used_at  VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT chk_api_tokens_kind CHECK (kind IN ('access', 'personal')),
  CONSTRAINT chk_api_tokens_session
    CHECK ((kind = 'access' AND session_id IS NOT NULL) OR (kind = 'personal' AND session_id IS NULL)),
  CONSTRAINT fk_api_tokens_session FOREIGN KEY (session_id) REFERENCES sessions (id),
  INDEX idx_api_tokens_email (email),
  INDEX idx_api_tokens_session_id (session_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
