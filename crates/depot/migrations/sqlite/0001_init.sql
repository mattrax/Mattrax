-- Mattrax metadata schema (SQLite).
-- Squashed initial schema; existing databases must be deleted before upgrading.

-- Tenants
CREATE TABLE tenants (
  id               TEXT PRIMARY KEY,
  name             TEXT NOT NULL,
  domain           TEXT NULL UNIQUE,
  management_host  TEXT NULL UNIQUE,
  created_by       TEXT NOT NULL,
  created_at       TEXT NOT NULL,
  deleted_at       TEXT NULL,
  purge_started_at TEXT NULL,
  services_allowance TEXT NULL
);

-- Deployments and secrets
CREATE TABLE deployments (
  tenant_id     TEXT NOT NULL REFERENCES tenants(id),
  id            TEXT NOT NULL,
  base_id       TEXT NULL,
  config_sha256 TEXT NOT NULL,
  message       TEXT NULL,
  created_at    TEXT NOT NULL,
  created_by    TEXT NOT NULL,
  warnings      TEXT NOT NULL DEFAULT '[]',
  android_manifest TEXT NULL,
  apple_bundle  TEXT NULL,
  -- NULL while the deployment is a draft; its files may still be uploading.
  committed_at  TEXT NULL,
  -- False for a draft whose configuration waits for its files before it compiles.
  compiled      INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (tenant_id, id)
);

-- Append-only log of every activation. A deployment with no rows is pending.
CREATE TABLE deployment_activations (
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  seq          INTEGER NOT NULL,
  deployment_id TEXT NOT NULL,
  actor        TEXT NOT NULL,
  activated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, seq),
  FOREIGN KEY (tenant_id, deployment_id) REFERENCES deployments (tenant_id, id)
);
CREATE INDEX deployment_activations_deployment ON deployment_activations (tenant_id, deployment_id);

-- The objects a deployment depends on: its files, and the content-addressed objects written
-- for it. `kind` says which. `uploaded` marks a row whose draft is responsible for freeing the
-- object: a file it told the client to upload, or an object it wrote. Expiring a draft deletes
-- each such object that no row references any more.
CREATE TABLE deployment_assets (
  tenant_id     TEXT NOT NULL,
  deployment_id TEXT NOT NULL,
  kind          TEXT NOT NULL,
  sha256        TEXT NOT NULL,
  uploaded      INTEGER NOT NULL,
  PRIMARY KEY (tenant_id, deployment_id, kind, sha256),
  FOREIGN KEY (tenant_id, deployment_id) REFERENCES deployments (tenant_id, id)
);
CREATE INDEX deployment_assets_object ON deployment_assets (tenant_id, kind, sha256);

-- Objects that expiring a draft freed, waiting to be deleted from storage. The purge deletes each
-- object and then its row, so a row outlives its object only across a crash, and the next pass
-- finishes the job. Commit refuses a draft that references a listed object.
CREATE TABLE deployment_object_deletions (
  tenant_id TEXT NOT NULL,
  kind      TEXT NOT NULL,
  sha256    TEXT NOT NULL,
  PRIMARY KEY (tenant_id, kind, sha256)
);

-- A version row is never deleted. Deleting a secret sets deleted_at, and
-- clears the envelope once no deployment references the version.
CREATE TABLE secret_versions (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  name       TEXT NOT NULL,
  version    INTEGER NOT NULL,
  envelope   BLOB NULL,
  created_at TEXT NOT NULL,
  created_by TEXT NOT NULL,
  deleted_at TEXT NULL,
  PRIMARY KEY (tenant_id, name, version),
  CHECK (deleted_at IS NOT NULL OR envelope IS NOT NULL)
);

CREATE TABLE deployment_secret_refs (
  tenant_id  TEXT NOT NULL,
  deployment_id TEXT NOT NULL,
  name       TEXT NOT NULL,
  version    INTEGER NOT NULL,
  PRIMARY KEY (tenant_id, deployment_id, name),
  FOREIGN KEY (tenant_id, deployment_id) REFERENCES deployments(tenant_id, id),
  FOREIGN KEY (tenant_id, name, version) REFERENCES secret_versions(tenant_id, name, version)
);

-- Android policies, enrollment and devices
CREATE TABLE android_policies (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  source_key TEXT NOT NULL,
  policy_id  TEXT NOT NULL,
  PRIMARY KEY (tenant_id, source_key)
);


CREATE TABLE devices (
  tenant_id         TEXT NOT NULL REFERENCES tenants(id),
  id                TEXT NOT NULL,
  platform          TEXT NOT NULL CHECK (platform IN ('android','apple')),
  state             TEXT NOT NULL CHECK (state IN ('enrolling','enrolled','unenrolling','unenroll_unconfirmed','unenrolled','revoked')),
  unenroll_resume   TEXT NULL CHECK (unenroll_resume IN ('enrolling','enrolled')),
  version           INTEGER NOT NULL DEFAULT 0,
  request_sequence  INTEGER NULL,
  manifest_token    TEXT NULL,
  approval_id       TEXT NULL,
  mode              TEXT NULL,
  hardware_id       TEXT NULL,
  public_key_spki   BLOB NULL,
  certificate_id    TEXT NULL,
  enrolled_user     TEXT NULL,
  enrolled_at       TEXT NOT NULL,
  last_check_in_at  TEXT NULL,
  facts             TEXT NOT NULL,
  platform_state    TEXT NOT NULL,
  wake_seq          INTEGER NOT NULL DEFAULT 0,
  wake_reason       TEXT NULL,
  wake_at           TEXT NULL,
  CHECK ((wake_seq = 0 AND wake_reason IS NULL AND wake_at IS NULL) OR (wake_seq > 0 AND wake_reason IS NOT NULL AND wake_at IS NOT NULL)),
  PRIMARY KEY (tenant_id, id),
  UNIQUE (tenant_id, hardware_id),
  UNIQUE (tenant_id, public_key_spki)
);
CREATE INDEX devices_certificate ON devices (certificate_id);
CREATE INDEX devices_state ON devices (tenant_id, state, last_check_in_at);


CREATE TABLE pki_state (
  "key"      TEXT PRIMARY KEY,
  value      TEXT NOT NULL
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
  PRIMARY KEY (tenant_id, issuer_id),
  UNIQUE (tenant_id, generation)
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
  state                     TEXT NOT NULL,
  csr_der                   BLOB NULL,
  plist                     BLOB NULL,
  certificate_pem           TEXT NULL,
  topic                     TEXT NULL,
  fingerprint               TEXT NULL,
  not_before                TEXT NULL,
  not_after                 TEXT NULL,
  imported_by               TEXT NULL,
  imported_at               TEXT NULL,
  created_by                TEXT NOT NULL,
  created_at                TEXT NOT NULL,
  CHECK (
    (state = 'signed' AND csr_der IS NOT NULL AND plist IS NOT NULL
      AND certificate_pem IS NULL AND imported_at IS NULL)
    OR (state = 'imported' AND csr_der IS NULL AND plist IS NULL
      AND certificate_pem IS NOT NULL AND topic IS NOT NULL AND fingerprint IS NOT NULL
      AND not_before IS NOT NULL AND not_after IS NOT NULL AND imported_by IS NOT NULL
      AND imported_at IS NOT NULL)
  )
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
  requested_by     TEXT NULL,
  delivered_at     TEXT NULL,
  acknowledged_at  TEXT NULL,
  completed_at     TEXT NULL,
  cancelled_at     TEXT NULL,
  failed_at        TEXT NULL,
  error            TEXT NULL,
  result           TEXT NULL,
  state            TEXT NOT NULL CHECK (state IN ('queued','delivered','deferred','acknowledged','completed','failed','cancelled')),
  version          INTEGER NOT NULL DEFAULT 0,
  UNIQUE (tenant_id, id),
  FOREIGN KEY (tenant_id, device_id) REFERENCES devices(tenant_id, id)
);
CREATE INDEX idx_device_actions_device
  ON device_actions(tenant_id, device_id, requested_at);
CREATE INDEX idx_device_actions_type
  ON device_actions(tenant_id, device_id, action_type);

CREATE TABLE ephemeral_values (
  kind       TEXT NOT NULL,
  "key"      TEXT NOT NULL,
  value      BLOB NULL,
  expires_at TEXT NOT NULL,
  PRIMARY KEY (kind, "key")
);
CREATE INDEX ephemeral_values_expires ON ephemeral_values (expires_at);
