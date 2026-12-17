-- Android device management schema (SQLite).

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

CREATE TABLE tenant_domains (
  tenant_id TEXT PRIMARY KEY REFERENCES tenants(id),
  domain    TEXT NULL UNIQUE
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
  csr_public_key_sha256  TEXT NOT NULL,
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
  ON enrollment_sessions(token_sha256, csr_public_key_sha256);

CREATE TABLE devices (
  id                       TEXT PRIMARY KEY,
  tenant_id                TEXT NOT NULL REFERENCES tenants(id),
  mode                     TEXT NOT NULL,
  state                    TEXT NOT NULL,
  user_unenroll_allowed    INTEGER NOT NULL,
  facts                    TEXT NOT NULL,
  manifest_token           TEXT NULL,
  last_status_token        TEXT NULL,
  statuses                 TEXT NOT NULL,
  last_error               TEXT NULL,
  current_certificate_id   TEXT NULL,
  pending_certificate_id   TEXT NULL,
  csr_public_key_sha256    TEXT NULL,
  approved_by              TEXT NULL,
  enrolled_at              TEXT NOT NULL,
  last_check_in_at         TEXT NULL,
  unenroll_command_id      TEXT NULL,
  unenroll_factory_reset   INTEGER NOT NULL,
  unenroll_requested_at    TEXT NULL,
  unenroll_delivered_at    TEXT NULL,
  unenroll_acknowledged_at TEXT NULL,
  unenroll_completed_at    TEXT NULL,
  unenroll_cancelled_at    TEXT NULL,
  created_at               TEXT NOT NULL
);
CREATE INDEX idx_devices_tenant_mode_state ON devices(tenant_id, mode, state);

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
CREATE INDEX idx_issued_certificates_issuer_serial
  ON issued_certificates(issuer_id, serial);

CREATE TABLE device_commands (
  id              TEXT PRIMARY KEY,
  tenant_id       TEXT NOT NULL REFERENCES tenants(id),
  device_id       TEXT NOT NULL,
  factory_reset   INTEGER NOT NULL,
  state           TEXT NOT NULL,
  created_at      TEXT NOT NULL,
  delivered_at    TEXT NULL,
  acknowledged_at TEXT NULL,
  completed_at    TEXT NULL,
  detail          TEXT NULL
);
CREATE INDEX idx_device_commands_device_state ON device_commands(device_id, state);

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
