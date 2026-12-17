-- OAuth 2.1 authorization server schema (MySQL 8).

ALTER TABLE sessions
  ADD COLUMN kind VARCHAR(16) NOT NULL DEFAULT 'oauth',
  ADD COLUMN principal VARCHAR(16) NOT NULL DEFAULT 'account',
  ADD COLUMN client_id VARCHAR(512) NOT NULL DEFAULT 'mttx-cli',
  ADD COLUMN client_source VARCHAR(16) NOT NULL DEFAULT 'built-in',
  ADD COLUMN client_snapshot TEXT NULL,
  ADD COLUMN scopes VARCHAR(1024) NOT NULL DEFAULT 'account:read tenants:read tenants:write deployments:read deployments:write deployments:approve deployments:promote secrets:read secrets:write files:read files:write devices:read devices:manage enrollments:create offline_access',
  ADD COLUMN idp VARCHAR(512) NULL,
  ADD COLUMN passkey_challenge TEXT NULL;

CREATE TABLE IF NOT EXISTS passkeys (
  credential_id VARCHAR(512) NOT NULL,
  email         VARCHAR(320) NOT NULL,
  public_key    BLOB NOT NULL,
  sign_count    BIGINT NOT NULL DEFAULT 0,
  transports    TEXT NULL,
  aaguid        VARCHAR(64) NULL,
  name          VARCHAR(255) NOT NULL,
  created_at    VARCHAR(40) NOT NULL,
  last_used_at  VARCHAR(40) NULL,
  PRIMARY KEY (credential_id),
  INDEX idx_passkeys_email (email)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS oauth_clients (
  client_id     VARCHAR(512) NOT NULL,
  metadata      TEXT NOT NULL,
  redirect_uris TEXT NOT NULL,
  registered_ip VARCHAR(128) NULL,
  created_at    VARCHAR(40) NOT NULL,
  updated_at    VARCHAR(40) NOT NULL,
  PRIMARY KEY (client_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS oauth_requests (
  id                 VARCHAR(64) NOT NULL,
  client_id          VARCHAR(512) NOT NULL,
  client_source      VARCHAR(16) NOT NULL,
  client_snapshot    TEXT NOT NULL,
  redirect_uri       TEXT NULL,
  scopes             VARCHAR(1024) NOT NULL,
  pkce_challenge     VARCHAR(256) NULL,
  state              TEXT NULL,
  session_id         VARCHAR(64) NULL,
  approved_by        VARCHAR(320) NULL,
  status             VARCHAR(16) NOT NULL,
  code_hash          BLOB NULL,
  code_expires_at    VARCHAR(40) NULL,
  device_code_hash   BLOB NULL,
  user_code          VARCHAR(32) NULL,
  poll_interval      INT NULL,
  last_polled_at     VARCHAR(40) NULL,
  issued_session_id  VARCHAR(64) NULL,
  expires_at         VARCHAR(40) NOT NULL,
  created_at         VARCHAR(40) NOT NULL,
  approved_at        VARCHAR(40) NULL,
  consumed_at        VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_oauth_requests_session FOREIGN KEY (session_id) REFERENCES sessions (id),
  CONSTRAINT fk_oauth_requests_issued_session FOREIGN KEY (issued_session_id) REFERENCES sessions (id),
  UNIQUE KEY idx_oauth_requests_user_code (user_code),
  INDEX idx_oauth_requests_code_hash (code_hash),
  INDEX idx_oauth_requests_device_code_hash (device_code_hash)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
