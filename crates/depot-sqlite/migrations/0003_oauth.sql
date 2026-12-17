-- OAuth 2.1 authorization server schema (SQLite).

ALTER TABLE sessions ADD COLUMN kind TEXT NOT NULL DEFAULT 'oauth' CHECK (kind IN ('browser', 'oauth'));
ALTER TABLE sessions ADD COLUMN principal TEXT NOT NULL DEFAULT 'account' CHECK (principal IN ('account', 'user'));
ALTER TABLE sessions ADD COLUMN client_id TEXT NOT NULL DEFAULT 'mttx-cli';
ALTER TABLE sessions ADD COLUMN client_source TEXT NOT NULL DEFAULT 'built-in';
ALTER TABLE sessions ADD COLUMN client_snapshot TEXT NULL;
ALTER TABLE sessions ADD COLUMN scopes TEXT NOT NULL DEFAULT 'account:read tenants:read tenants:write deployments:read deployments:write deployments:approve deployments:promote secrets:read secrets:write files:read files:write devices:read devices:manage enrollments:create offline_access';
ALTER TABLE sessions ADD COLUMN idp TEXT NULL;
ALTER TABLE sessions ADD COLUMN passkey_challenge TEXT NULL;

CREATE TABLE passkeys (
  credential_id TEXT PRIMARY KEY,
  email         TEXT NOT NULL,
  public_key    BLOB NOT NULL,
  sign_count    INTEGER NOT NULL DEFAULT 0,
  transports    TEXT NULL,
  aaguid        TEXT NULL,
  name          TEXT NOT NULL,
  created_at    TEXT NOT NULL,
  last_used_at  TEXT NULL
);
CREATE INDEX idx_passkeys_email ON passkeys(email);

CREATE TABLE oauth_clients (
  client_id     TEXT PRIMARY KEY,
  metadata      TEXT NOT NULL,
  redirect_uris TEXT NOT NULL,
  registered_ip TEXT NULL,
  created_at    TEXT NOT NULL,
  updated_at    TEXT NOT NULL
);

CREATE TABLE oauth_requests (
  id                 TEXT PRIMARY KEY,
  client_id          TEXT NOT NULL,
  client_source      TEXT NOT NULL,
  client_snapshot    TEXT NOT NULL,
  redirect_uri       TEXT NULL,
  scopes             TEXT NOT NULL,
  pkce_challenge     TEXT NULL,
  state              TEXT NULL,
  session_id         TEXT NULL REFERENCES sessions(id),
  approved_by        TEXT NULL,
  status             TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'denied', 'code_issued', 'consumed')),
  code_hash          BLOB NULL,
  code_expires_at    TEXT NULL,
  device_code_hash   BLOB NULL,
  user_code          TEXT NULL,
  poll_interval      INTEGER NULL,
  last_polled_at     TEXT NULL,
  issued_session_id  TEXT NULL REFERENCES sessions(id),
  expires_at         TEXT NOT NULL,
  created_at         TEXT NOT NULL,
  approved_at        TEXT NULL,
  consumed_at        TEXT NULL
);
CREATE INDEX idx_oauth_requests_code_hash ON oauth_requests(code_hash);
CREATE INDEX idx_oauth_requests_device_code_hash ON oauth_requests(device_code_hash);
CREATE UNIQUE INDEX idx_oauth_requests_user_code ON oauth_requests(user_code) WHERE user_code IS NOT NULL;
