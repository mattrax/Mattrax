-- Apple MDM schema (SQLite).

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
  UNIQUE (tenant_id, udid)
);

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
  revoked_at            TEXT NULL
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
  certificate_secret_name   TEXT NOT NULL,
  private_key_secret_name   TEXT NOT NULL,
  encrypted_key             TEXT NOT NULL,
  csr_der                   BLOB NOT NULL,
  link_id                   TEXT NOT NULL,
  poll_token                TEXT NOT NULL,
  verification_url          TEXT NOT NULL,
  state                     TEXT NOT NULL,
  plist                     BLOB NULL,
  topic                     TEXT NULL,
  fingerprint               TEXT NULL,
  not_before                TEXT NULL,
  not_after                 TEXT NULL,
  certificate_version       INTEGER NULL,
  private_key_version       INTEGER NULL,
  created_at                TEXT NOT NULL,
  updated_at                TEXT NOT NULL,
  completed_at              TEXT NULL
);
