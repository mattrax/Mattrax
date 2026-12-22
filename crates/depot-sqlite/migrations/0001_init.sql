-- Mattrax metadata schema (SQLite).
-- Squashed initial schema; existing databases must be deleted before upgrading.

-- Tenants, accounts and domains
CREATE TABLE tenants (
  id                TEXT PRIMARY KEY,
  name              TEXT NOT NULL,
  latest_version    INTEGER NOT NULL DEFAULT 0,
  active_version    INTEGER NULL,
  created_at        TEXT NOT NULL,
  deleted_at        TEXT NULL,
  purge_started_at  TEXT NULL
);

CREATE TABLE tenant_accounts (
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, email)
);
CREATE INDEX idx_tenant_accounts_email ON tenant_accounts(email);

CREATE TABLE tenant_domains (
  tenant_id TEXT PRIMARY KEY REFERENCES tenants(id),
  domain    TEXT NULL UNIQUE
);

-- Logins, sessions and OAuth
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
  revoked_at TEXT NULL,
  kind       TEXT NOT NULL DEFAULT 'oauth' CHECK (kind IN ('browser', 'oauth')),
  principal  TEXT NOT NULL DEFAULT 'account' CHECK (principal IN ('account', 'user')),
  client_id  TEXT NOT NULL DEFAULT 'mttx-cli',
  scopes     TEXT NOT NULL DEFAULT 'account:read tenants:read tenants:write deployments:read deployments:write deployments:approve deployments:promote secrets:read secrets:write devices:read devices:manage enrollments:create apns:read apns:write offline_access',
  idp        TEXT NULL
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
  email         TEXT NOT NULL,
  session_id    TEXT NOT NULL REFERENCES sessions(id),
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  last_used_at  TEXT NULL
);
CREATE INDEX idx_api_tokens_email ON api_tokens(email);
CREATE INDEX idx_api_tokens_session_id ON api_tokens(session_id);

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

-- Deployments, secrets and files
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
  warnings      TEXT NOT NULL DEFAULT '[]',
  PRIMARY KEY (tenant_id, version)
);

CREATE TABLE deployment_accounts (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version, email),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

CREATE TABLE secret_versions (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  name       TEXT NOT NULL,
  version    INTEGER NOT NULL,
  envelope   BLOB NOT NULL,
  created_at TEXT NOT NULL,
  deleted_at TEXT NULL,
  PRIMARY KEY (tenant_id, name, version)
);

-- Highest version ever allocated per secret. Version rows can be removed
-- when a secret is deleted, but their numbers are never handed out again.
CREATE TABLE secret_names (
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  name         TEXT NOT NULL,
  last_version INTEGER NOT NULL,
  PRIMARY KEY (tenant_id, name)
);

CREATE TABLE deployment_secret_refs (
  tenant_id  TEXT NOT NULL,
  deployment INTEGER NOT NULL,
  name       TEXT NOT NULL,
  version    INTEGER NOT NULL,
  PRIMARY KEY (tenant_id, deployment, name),
  FOREIGN KEY (tenant_id, deployment) REFERENCES deployments(tenant_id, version)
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

-- Android policies, declarations, enrollment and devices
CREATE TABLE android_policies (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  source_key TEXT NOT NULL,
  policy_id  TEXT NOT NULL,
  revision   TEXT NOT NULL,
  PRIMARY KEY (tenant_id, source_key)
);

CREATE TABLE android_declarations (
  tenant_id      TEXT NOT NULL REFERENCES tenants(id),
  declaration_id TEXT NOT NULL,
  token          TEXT NOT NULL,
  content        TEXT NOT NULL,
  created_at     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, declaration_id, token)
);

CREATE TABLE android_manifests (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  token      TEXT NOT NULL,
  manifest   TEXT NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, token)
);

CREATE TABLE deployment_android (
  tenant_id      TEXT NOT NULL,
  version        INTEGER NOT NULL,
  manifest_token TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

CREATE TABLE enrollment_tokens (
  token_sha256 BLOB PRIMARY KEY,
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  mode         TEXT NULL,
  expires_at   TEXT NOT NULL,
  consumed_at  TEXT NULL,
  created_at   TEXT NOT NULL
);

CREATE TABLE enrollment_sessions (
  id                     TEXT PRIMARY KEY,
  tenant_id              TEXT NOT NULL REFERENCES tenants(id),
  mode                   TEXT NOT NULL,
  device_public_key_spki TEXT NOT NULL,
  pkce_challenge         TEXT NOT NULL,
  state                  TEXT NOT NULL,
  token_sha256           BLOB NULL,
  email                  TEXT NULL,
  code_sha256            BLOB NULL,
  approver               TEXT NULL,
  expires_at             TEXT NOT NULL,
  approved_at            TEXT NULL,
  consumed_at            TEXT NULL,
  device_id              TEXT NULL,
  certificate_id         TEXT NULL,
  created_at             TEXT NOT NULL
);
CREATE INDEX idx_enrollment_sessions_token_key
  ON enrollment_sessions(token_sha256, device_public_key_spki);

CREATE TABLE devices (
  id                       TEXT PRIMARY KEY,
  tenant_id                TEXT NOT NULL REFERENCES tenants(id),
  mode                     TEXT NOT NULL,
  state                    TEXT NOT NULL,
  facts                    TEXT NOT NULL,
  manifest_token           TEXT NULL,
  last_status_token        TEXT NULL,
  statuses                 TEXT NOT NULL,
  last_error               TEXT NULL,
  current_certificate_id   TEXT NULL,
  pending_certificate_id   TEXT NULL,
  device_public_key_spki   TEXT NULL,
  request_sequence         INTEGER NOT NULL DEFAULT 0,
  approved_by              TEXT NULL,
  enrolled_at              TEXT NOT NULL,
  last_check_in_at         TEXT NULL,
  created_at               TEXT NOT NULL
);
CREATE INDEX idx_devices_tenant_mode_state ON devices(tenant_id, mode, state);
CREATE INDEX idx_devices_tenant_id ON devices(tenant_id, id);
CREATE INDEX idx_devices_tenant_manifest_token ON devices(tenant_id, manifest_token);

CREATE TABLE issued_certificates (
  id                     TEXT PRIMARY KEY,
  tenant_id              TEXT NOT NULL REFERENCES tenants(id),
  device_id              TEXT NULL,
  serial                 TEXT NOT NULL,
  issuer_id              TEXT NOT NULL,
  kind                   TEXT NOT NULL,
  certificate_chain_pem  TEXT NOT NULL,
  csr_public_key_sha256  TEXT NULL,
  issued_at              TEXT NOT NULL,
  expires_at             TEXT NOT NULL,
  activated_at           TEXT NULL,
  retired_at             TEXT NULL,
  revoked_at             TEXT NULL,
  UNIQUE (issuer_id, serial)
);
CREATE INDEX idx_issued_certificates_tenant_device
  ON issued_certificates(tenant_id, device_id);

CREATE TABLE wake_rows (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  tenant_id  TEXT NOT NULL,
  device_id  TEXT NOT NULL,
  reason     TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX idx_wake_rows_device_id ON wake_rows(device_id, id);

CREATE TABLE pki_state (
  "key"      TEXT PRIMARY KEY,
  value      TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE depot_leases (
  name       TEXT PRIMARY KEY,
  holder     TEXT NOT NULL,
  expires_at TEXT NOT NULL
);

-- Apple MDM
CREATE TABLE apple_devices (
  id               TEXT PRIMARY KEY,
  tenant_id        TEXT NOT NULL REFERENCES tenants(id),
  udid             TEXT NOT NULL,
  enrollment_id    TEXT NULL,
  serial_number    TEXT NULL,
  device_name      TEXT NULL,
  model            TEXT NULL,
  model_identifier TEXT NULL,
  product_name     TEXT NULL,
  os_version       TEXT NULL,
  build_version    TEXT NULL,
  state            TEXT NOT NULL,
  certificate_id   TEXT NULL,
  topic            TEXT NULL,
  push_token       BLOB NULL,
  push_magic       TEXT NULL,
  unlock_token     BLOB NULL,
  bootstrap_token  BLOB NULL,
  facts            TEXT NOT NULL DEFAULT '{}',
  manifest_token   TEXT NULL,
  last_check_in_at TEXT NULL,
  enrolled_at      TEXT NULL,
  unenrolled_at    TEXT NULL,
  created_at       TEXT NOT NULL,
  supervised       INTEGER NULL,
  enrollment_link_id TEXT NULL,
  UNIQUE (tenant_id, udid)
);
CREATE INDEX idx_apple_devices_tenant_id ON apple_devices(tenant_id, id);
CREATE INDEX idx_apple_devices_enrollment_link ON apple_devices(tenant_id, enrollment_link_id);
CREATE INDEX idx_apple_devices_certificate_id ON apple_devices(certificate_id);

CREATE TABLE apple_user_channels (
  tenant_id       TEXT NOT NULL,
  device_id       TEXT NOT NULL,
  user_id         TEXT NOT NULL,
  enrollment_id   TEXT NULL,
  user_short_name TEXT NULL,
  user_long_name  TEXT NULL,
  topic           TEXT NULL,
  push_token      BLOB NULL,
  push_magic      TEXT NULL,
  configured      INTEGER NOT NULL DEFAULT 0,
  updated_at      TEXT NOT NULL,
  created_at      TEXT NOT NULL,
  PRIMARY KEY (tenant_id, device_id, user_id)
);

CREATE TABLE apple_enrollments (
  id           TEXT PRIMARY KEY,
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  token_sha256 BLOB NOT NULL UNIQUE,
  expires_at   TEXT NOT NULL,
  max_devices  INTEGER NULL,
  created_at   TEXT NOT NULL
);

CREATE TABLE apple_scep_challenges (
  challenge_sha256 BLOB PRIMARY KEY,
  tenant_id        TEXT NOT NULL,
  enrollment_id    TEXT NOT NULL,
  udid             TEXT NOT NULL,
  serial_number    TEXT NOT NULL,
  expires_at       TEXT NOT NULL,
  consumed_at      TEXT NULL,
  created_at       TEXT NOT NULL
);

CREATE TABLE apple_ca (
  tenant_id       TEXT NOT NULL,
  issuer_id       TEXT NOT NULL,
  generation      INTEGER NOT NULL,
  cert_pem        TEXT NOT NULL,
  key_storage_key TEXT NOT NULL,
  created_at      TEXT NOT NULL,
  not_after       TEXT NOT NULL,
  retired_at      TEXT NULL,
  is_current      INTEGER NOT NULL,
  PRIMARY KEY (tenant_id, issuer_id)
);

CREATE TABLE apple_issued_certificates (
  id                    TEXT PRIMARY KEY,
  tenant_id             TEXT NOT NULL REFERENCES tenants(id),
  device_id             TEXT NULL,
  serial                TEXT NOT NULL UNIQUE,
  issuer_id             TEXT NOT NULL,
  certificate_chain_pem TEXT NOT NULL,
  issued_at             TEXT NOT NULL,
  expires_at            TEXT NOT NULL,
  revoked_at            TEXT NULL,
  enrollment_id         TEXT NOT NULL,
  udid                  TEXT NOT NULL,
  serial_number         TEXT NOT NULL
);

CREATE TABLE apple_commands (
  id              TEXT PRIMARY KEY,
  tenant_id       TEXT NOT NULL REFERENCES tenants(id),
  device_id       TEXT NOT NULL,
  user_id         TEXT NULL,
  command_type    TEXT NOT NULL,
  payload         TEXT NOT NULL,
  state           TEXT NOT NULL,
  created_at      TEXT NOT NULL,
  delivered_at    TEXT NULL,
  acknowledged_at TEXT NULL,
  result          TEXT NULL
);
CREATE INDEX idx_apple_commands_device_state
  ON apple_commands(tenant_id, device_id, state);

CREATE TABLE apple_apns_requests (
  id                        TEXT PRIMARY KEY,
  tenant_id                 TEXT NOT NULL REFERENCES tenants(id),
  apple_id                  TEXT NOT NULL,
  encrypted_key             TEXT NOT NULL,
  csr_der                   BLOB NULL,
  state                     TEXT NOT NULL,
  plist                     BLOB NULL,
  certificate_pem           TEXT NULL,
  topic                     TEXT NULL,
  fingerprint               TEXT NULL,
  not_before                TEXT NULL,
  not_after                 TEXT NULL,
  created_by                TEXT NOT NULL,
  imported_by               TEXT NULL,
  created_at                TEXT NOT NULL,
  updated_at                TEXT NOT NULL,
  completed_at              TEXT NULL
);

-- Device actions
CREATE TABLE device_actions (
  id               TEXT PRIMARY KEY,
  tenant_id        TEXT NOT NULL REFERENCES tenants(id),
  device_id        TEXT NOT NULL,
  platform         TEXT NOT NULL,
  action_type      TEXT NOT NULL,
  parameters       TEXT NOT NULL,
  encrypted_secret TEXT NULL,
  requested_at     TEXT NOT NULL,
  requested_by     TEXT NOT NULL,
  delivered_at     TEXT NULL,
  acknowledged_at  TEXT NULL,
  completed_at     TEXT NULL,
  cancelled_at     TEXT NULL,
  failed_at        TEXT NULL,
  error            TEXT NULL
);
CREATE INDEX idx_device_actions_device
  ON device_actions(tenant_id, device_id, requested_at);
CREATE INDEX idx_device_actions_type
  ON device_actions(tenant_id, device_id, action_type);

-- Tenant links to Mattrax Services and their outbox
CREATE TABLE tenant_service_links (
  tenant_id             TEXT PRIMARY KEY REFERENCES tenants(id),
  link_id               TEXT NOT NULL UNIQUE,
  status                TEXT NOT NULL CHECK (status IN ('pending','active','revoked','replaced')),
  encrypted_private_key BLOB NULL,
  next_private_key      BLOB NULL,
  billing_status        TEXT NULL,
  last_success_at       TEXT NULL,
  last_error_code       TEXT NULL,
  last_error_message    TEXT NULL,
  last_error_at         TEXT NULL,
  apns_expiry_notice    TEXT NULL,
  created_at            TEXT NOT NULL
);

CREATE TABLE service_outbox (
  id              TEXT PRIMARY KEY,
  tenant_id       TEXT NOT NULL REFERENCES tenants(id),
  kind            TEXT NOT NULL CHECK (kind IN ('email','apns_sign')),
  payload         TEXT NOT NULL,
  state           TEXT NOT NULL CHECK (state IN ('pending','done','failed')),
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at TEXT NOT NULL,
  locked_until    TEXT NULL,
  expires_at      TEXT NOT NULL,
  last_error      TEXT NULL,
  result          TEXT NULL,
  completed_at    TEXT NULL,
  created_at      TEXT NOT NULL
);
CREATE INDEX service_outbox_due ON service_outbox (state, next_attempt_at);
CREATE INDEX service_outbox_tenant ON service_outbox (tenant_id, state);

CREATE TABLE tenant_sso_domains (
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  domain    TEXT NOT NULL,
  PRIMARY KEY (tenant_id, domain)
);
CREATE INDEX idx_tenant_sso_domains_domain ON tenant_sso_domains(domain);

CREATE TABLE ephemeral_values (
  kind       TEXT NOT NULL,
  "key"      TEXT NOT NULL,
  value      BLOB NULL,
  expires_at TEXT NOT NULL,
  PRIMARY KEY (kind, "key")
);
CREATE INDEX ephemeral_values_expires ON ephemeral_values (expires_at);
