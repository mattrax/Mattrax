-- Initial Mattrax metadata schema (SQLite).
DROP TABLE IF EXISTS depot_entries;

CREATE TABLE tenants (
  id                TEXT PRIMARY KEY,
  name              TEXT NOT NULL,
  latest_version    INTEGER NOT NULL DEFAULT 0,
  active_version    INTEGER NULL,
  created_at        TEXT NOT NULL,
  deleted_at        TEXT NULL,
  purge_started_at  TEXT NULL
);

CREATE TABLE deployments (
  tenant_id     TEXT NOT NULL REFERENCES tenants(id),
  version       INTEGER NOT NULL,
  base_version  INTEGER NULL,
  status        TEXT NOT NULL CHECK (status IN ('pending', 'approved')),
  config_sha256 TEXT NOT NULL,
  message       TEXT NULL,
  created_at    TEXT NOT NULL,
  created_by    TEXT NOT NULL,
  approved_at   TEXT NULL,
  approved_by   TEXT NULL,
  PRIMARY KEY (tenant_id, version)
);

CREATE TABLE deployment_accounts (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version, email),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

CREATE TABLE tenant_accounts (
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, email)
);
CREATE INDEX idx_tenant_accounts_email ON tenant_accounts(email);

CREATE TABLE secrets (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  name       TEXT NOT NULL,
  envelope   BLOB NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, name)
);

CREATE TABLE deployment_secrets (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  name      TEXT NOT NULL,
  envelope  BLOB NOT NULL,
  PRIMARY KEY (tenant_id, version, name),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

CREATE TABLE files (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  sha256     TEXT NOT NULL,
  size       INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, sha256)
);

CREATE TABLE deployment_files (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  sha256    TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version, sha256),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version),
  FOREIGN KEY (tenant_id, sha256) REFERENCES files(tenant_id, sha256)
);

CREATE TABLE logins (
  id         TEXT PRIMARY KEY,
  email      TEXT NOT NULL,
  code_hmac  BLOB NOT NULL,
  attempts   INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  used_at    TEXT NULL
);

CREATE TABLE sessions (
  id         TEXT PRIMARY KEY,
  email      TEXT NOT NULL,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  revoked_at TEXT NULL
);

CREATE TABLE refresh_tokens (
  id            TEXT PRIMARY KEY,
  session_id    TEXT NOT NULL REFERENCES sessions(id),
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  used_at       TEXT NULL
);
CREATE INDEX idx_refresh_tokens_session_id ON refresh_tokens(session_id);

CREATE TABLE api_tokens (
  id            TEXT PRIMARY KEY,
  kind          TEXT NOT NULL CHECK (kind IN ('access', 'personal')),
  email         TEXT NOT NULL,
  session_id    TEXT NULL REFERENCES sessions(id),
  name          TEXT NULL,
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  last_used_at  TEXT NULL,
  CHECK ((kind = 'access') = (session_id IS NOT NULL))
);
CREATE INDEX idx_api_tokens_email ON api_tokens(email);
CREATE INDEX idx_api_tokens_session_id ON api_tokens(session_id);
