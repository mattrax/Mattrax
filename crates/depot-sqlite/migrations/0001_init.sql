-- Mattrax metadata schema (SQLite).
-- Squashed initial schema; existing databases must be deleted before upgrading.

-- Tenants
CREATE TABLE tenants (
  id               TEXT PRIMARY KEY,
  name             TEXT NOT NULL,
  enrollment_token TEXT NOT NULL UNIQUE,
  domain           TEXT NULL UNIQUE,
  created_by       TEXT NOT NULL,
  latest_version   INTEGER NOT NULL DEFAULT 0,
  active_version   INTEGER NULL,
  created_at       TEXT NOT NULL,
  deleted_at       TEXT NULL,
  purge_started_at TEXT NULL
);

-- Sessions and the tenant access index
CREATE TABLE sessions (
  id                TEXT PRIMARY KEY,
  secret_sha256     BLOB NOT NULL UNIQUE,
  jkt               TEXT NULL,
  provider          TEXT NOT NULL,
  origin            TEXT NOT NULL,
  subject           TEXT NOT NULL,
  email             TEXT NULL,
  claims            TEXT NOT NULL,
  claims_checked_at TEXT NOT NULL,
  idp_refresh_token BLOB NULL,
  created_at        TEXT NOT NULL,
  revoked_at        TEXT NULL
);
CREATE INDEX sessions_claims_checked ON sessions (claims_checked_at);

CREATE TABLE tenant_grants (
  tenant_id   TEXT NOT NULL REFERENCES tenants(id),
  lookup_hash BLOB NOT NULL,
  PRIMARY KEY (tenant_id, lookup_hash)
);
CREATE INDEX tenant_grants_lookup ON tenant_grants (lookup_hash);

-- Deployments, secrets and files
CREATE TABLE deployments (
  tenant_id     TEXT NOT NULL REFERENCES tenants(id),
  version       INTEGER NOT NULL,
  base_version  INTEGER NULL,
  config_sha256 TEXT NOT NULL,
  message       TEXT NULL,
  created_at    TEXT NOT NULL,
  created_by    TEXT NOT NULL,
  warnings      TEXT NOT NULL DEFAULT '[]',
  PRIMARY KEY (tenant_id, version)
);

-- Append-only log of every activation. A deployment with no rows is pending.
CREATE TABLE deployment_activations (
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  seq          INTEGER NOT NULL,
  version      INTEGER NOT NULL,
  actor        TEXT NOT NULL,
  activated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, seq),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
);
CREATE INDEX deployment_activations_version ON deployment_activations (tenant_id, version);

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


CREATE TABLE devices (
  tenant_id         TEXT NOT NULL REFERENCES tenants(id),
  id                TEXT NOT NULL,
  platform          TEXT NOT NULL CHECK (platform IN ('android','apple')),
  state             TEXT NOT NULL CHECK (state IN ('enrolling','enrolled','unenrolling','unenroll_unconfirmed','unenrolled','revoked')),
  version           INTEGER NOT NULL DEFAULT 0,
  request_sequence  INTEGER NULL,
  manifest_token    TEXT NULL,
  approval_id       TEXT NULL,
  mode              TEXT NULL,
  hardware_id       TEXT NULL,
  public_key_spki   BLOB NULL,
  serial_number     TEXT NULL,
  name              TEXT NULL,
  model             TEXT NULL,
  certificate_id    TEXT NULL,
  enrolled_user     TEXT NULL,
  enrolled_at       TEXT NOT NULL,
  last_check_in_at  TEXT NULL,
  facts             TEXT NOT NULL,
  platform_state    TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, hardware_id),
  UNIQUE (tenant_id, public_key_spki)
);
CREATE INDEX devices_certificate ON devices (certificate_id);
CREATE INDEX devices_state ON devices (tenant_id, state, last_check_in_at);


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

CREATE TABLE apple_user_channels (
  tenant_id       TEXT NOT NULL,
  device_id       TEXT NOT NULL,
  user_id         TEXT NOT NULL,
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
  udid                  TEXT NOT NULL,
  serial_number         TEXT NOT NULL,
  enrolled_user         TEXT NULL
);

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
  error            TEXT NULL,
  state            TEXT NOT NULL CHECK (state IN ('queued','delivered','acknowledged','completed','failed','cancelled')),
  state_data       TEXT NOT NULL DEFAULT '{}',
  version          INTEGER NOT NULL DEFAULT 0,
  UNIQUE (tenant_id, id),
  FOREIGN KEY (tenant_id, device_id) REFERENCES devices(tenant_id, id)
);
CREATE INDEX idx_device_actions_device
  ON device_actions(tenant_id, device_id, requested_at);
CREATE INDEX idx_device_actions_type
  ON device_actions(tenant_id, device_id, action_type);

CREATE TABLE apple_commands (
  id               TEXT PRIMARY KEY,
  tenant_id        TEXT NOT NULL REFERENCES tenants(id),
  device_id        TEXT NOT NULL,
  user_id          TEXT NULL,
  command_type     TEXT NOT NULL,
  payload          TEXT NOT NULL,
  state            TEXT NOT NULL CHECK (state IN ('queued','delivered','done')),
  state_data       TEXT NOT NULL DEFAULT '{}',
  version          INTEGER NOT NULL DEFAULT 0,
  device_action_id TEXT NULL,
  created_at       TEXT NOT NULL,
  delivered_at     TEXT NULL,
  acknowledged_at  TEXT NULL,
  result           TEXT NULL,
  FOREIGN KEY (tenant_id, device_action_id)
    REFERENCES device_actions(tenant_id, id)
);
CREATE INDEX idx_apple_commands_device_state
  ON apple_commands(tenant_id, device_id, state);

-- Tenant links to Mattrax Services. One row per tenant, keyed by the link ID.
CREATE TABLE tenant_service_links (
  tenant_id             TEXT PRIMARY KEY REFERENCES tenants(id),
  link_id               TEXT NOT NULL UNIQUE,
  status                TEXT NOT NULL CHECK (status IN ('active','revoked')),
  encrypted_private_key BLOB NOT NULL,
  billing_status        TEXT NULL,
  billing_url           TEXT NULL,
  last_heartbeat_at     TEXT NULL,
  last_error            TEXT NULL
);

CREATE TABLE ephemeral_values (
  kind       TEXT NOT NULL,
  "key"      TEXT NOT NULL,
  value      BLOB NULL,
  expires_at TEXT NOT NULL,
  PRIMARY KEY (kind, "key")
);
CREATE INDEX ephemeral_values_expires ON ephemeral_values (expires_at);
