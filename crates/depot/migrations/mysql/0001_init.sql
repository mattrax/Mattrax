-- Mattrax metadata schema (MySQL 8).
-- Squashed initial schema; existing databases must be deleted before upgrading.

-- Tenants
CREATE TABLE tenants (
  id               VARCHAR(64) NOT NULL,
  name             VARCHAR(255) NOT NULL,
  domain           VARCHAR(255) NULL,
  management_host  VARCHAR(255) NULL,
  created_by       TEXT NOT NULL,
  created_at       VARCHAR(40) NOT NULL,
  deleted_at       VARCHAR(40) NULL,
  purge_started_at VARCHAR(40) NULL,
  services_allowance TEXT NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_tenants_domain UNIQUE (domain),
  CONSTRAINT uq_tenants_management_host UNIQUE (management_host)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Deployments and secrets
CREATE TABLE deployments (
  tenant_id     VARCHAR(64) NOT NULL,
  id            VARCHAR(64) NOT NULL,
  base_id       VARCHAR(64) NULL,
  config_sha256 VARCHAR(64) NOT NULL,
  message       TEXT NULL,
  created_at    VARCHAR(40) NOT NULL,
  created_by    TEXT NOT NULL,
  warnings      LONGTEXT NULL,
  android_manifest VARCHAR(64) NULL,
  apple_bundle  VARCHAR(64) NULL,
  -- NULL while the deployment is a draft; its files may still be uploading.
  committed_at  VARCHAR(40) NULL,
  -- False for a draft whose configuration waits for its files before it compiles.
  compiled      TINYINT NOT NULL DEFAULT 1,
  PRIMARY KEY (tenant_id, id),
  CONSTRAINT fk_deployments_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Append-only log of every activation. A deployment with no rows is pending.
CREATE TABLE deployment_activations (
  tenant_id    VARCHAR(64) NOT NULL,
  seq          INT NOT NULL,
  deployment_id VARCHAR(64) NOT NULL,
  actor        TEXT NOT NULL,
  activated_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, seq),
  INDEX deployment_activations_deployment (tenant_id, deployment_id),
  CONSTRAINT fk_deployment_activations_deployment
    FOREIGN KEY (tenant_id, deployment_id) REFERENCES deployments (tenant_id, id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- The objects a deployment depends on: its files, and the content-addressed objects written
-- for it. `kind` says which. `uploaded` marks a row whose draft is responsible for freeing the
-- object: a file it told the client to upload, or an object it wrote. Expiring a draft deletes
-- each such object that no row references any more.
CREATE TABLE deployment_assets (
  tenant_id     VARCHAR(64) NOT NULL,
  deployment_id VARCHAR(64) NOT NULL,
  kind          VARCHAR(32) NOT NULL,
  sha256        VARCHAR(64) NOT NULL,
  uploaded      TINYINT NOT NULL,
  PRIMARY KEY (tenant_id, deployment_id, kind, sha256),
  INDEX deployment_assets_object (tenant_id, kind, sha256),
  CONSTRAINT fk_deployment_assets_deployment
    FOREIGN KEY (tenant_id, deployment_id) REFERENCES deployments (tenant_id, id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Objects that expiring a draft freed, waiting to be deleted from storage. The purge deletes each
-- object and then its row, so a row outlives its object only across a crash, and the next pass
-- finishes the job. Commit refuses a draft that references a listed object.
CREATE TABLE deployment_object_deletions (
  tenant_id VARCHAR(64) NOT NULL,
  kind      VARCHAR(32) NOT NULL,
  sha256    VARCHAR(64) NOT NULL,
  PRIMARY KEY (tenant_id, kind, sha256)
);

-- A version row is never deleted. Deleting a secret sets deleted_at, and
-- clears the envelope once no deployment references the version.
CREATE TABLE secret_versions (
  tenant_id  VARCHAR(64) NOT NULL,
  name       VARCHAR(255) NOT NULL,
  version    INT NOT NULL,
  envelope   LONGBLOB NULL,
  created_at VARCHAR(40) NOT NULL,
  created_by TEXT NOT NULL,
  deleted_at VARCHAR(40) NULL,
  PRIMARY KEY (tenant_id, name, version),
  CONSTRAINT chk_secret_versions_value CHECK (deleted_at IS NOT NULL OR envelope IS NOT NULL),
  CONSTRAINT fk_secret_versions_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE deployment_secret_refs (
  tenant_id  VARCHAR(64) NOT NULL,
  deployment_id VARCHAR(64) NOT NULL,
  name       VARCHAR(255) NOT NULL,
  version    INT NOT NULL,
  PRIMARY KEY (tenant_id, deployment_id, name),
  CONSTRAINT fk_deployment_secret_refs_deployment
    FOREIGN KEY (tenant_id, deployment_id) REFERENCES deployments (tenant_id, id),
  CONSTRAINT fk_deployment_secret_refs_version
    FOREIGN KEY (tenant_id, name, version) REFERENCES secret_versions (tenant_id, name, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Android policies, enrollment and devices
CREATE TABLE android_policies (
  tenant_id  VARCHAR(64) NOT NULL,
  source_key VARCHAR(512) NOT NULL,
  policy_id  VARCHAR(64) NOT NULL,
  PRIMARY KEY (tenant_id, source_key),
  CONSTRAINT fk_android_policies_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE devices (
  tenant_id         VARCHAR(64) NOT NULL,
  id                VARCHAR(128) NOT NULL,
  platform          VARCHAR(16) NOT NULL,
  state             VARCHAR(32) NOT NULL,
  unenroll_resume   VARCHAR(16) NULL,
  version           INT NOT NULL DEFAULT 0,
  request_sequence  BIGINT NULL,
  manifest_token    VARCHAR(64) NULL,
  approval_id       VARCHAR(128) NULL,
  mode              VARCHAR(32) NULL,
  hardware_id       VARCHAR(128) NULL,
  public_key_spki   VARBINARY(512) NULL,
  certificate_id    VARCHAR(128) NULL,
  enrolled_user     TEXT NULL,
  enrolled_at       VARCHAR(40) NOT NULL,
  last_check_in_at  VARCHAR(40) NULL,
  facts             LONGTEXT NOT NULL,
  platform_state    LONGTEXT NOT NULL,
  wake_seq          BIGINT NOT NULL DEFAULT 0,
  wake_reason       VARCHAR(32) NULL,
  wake_at           VARCHAR(40) NULL,
  PRIMARY KEY (tenant_id, id),
  CONSTRAINT chk_devices_wake CHECK ((wake_seq = 0 AND wake_reason IS NULL AND wake_at IS NULL) OR (wake_seq > 0 AND wake_reason IS NOT NULL AND wake_at IS NOT NULL)),
  CONSTRAINT fk_devices_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  CONSTRAINT uq_devices_tenant_hardware UNIQUE (tenant_id, hardware_id),
  CONSTRAINT uq_devices_tenant_key UNIQUE (tenant_id, public_key_spki),
  CONSTRAINT chk_devices_platform CHECK (platform IN ('android','apple')),
  CONSTRAINT chk_devices_state CHECK (state IN ('enrolling','enrolled','unenrolling','unenroll_unconfirmed','unenrolled','revoked')),
  INDEX devices_certificate (certificate_id),
  INDEX devices_state (tenant_id, state, last_check_in_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE pki_state (
  `key`      VARCHAR(128) NOT NULL,
  value      LONGTEXT NOT NULL,
  PRIMARY KEY (`key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;


-- Apple MDM
CREATE TABLE apple_user_channels (
  tenant_id       VARCHAR(64) NOT NULL,
  device_id       VARCHAR(128) NOT NULL,
  user_id         VARCHAR(255) NOT NULL,
  user_short_name VARCHAR(255) NULL,
  user_long_name  VARCHAR(255) NULL,
  topic           VARCHAR(512) NULL,
  push_token      LONGBLOB NULL,
  push_magic      VARCHAR(255) NULL,
  configured      TINYINT NOT NULL DEFAULT 0,
  updated_at      VARCHAR(40) NOT NULL,
  created_at      VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, device_id, user_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE apple_ca (
  tenant_id       VARCHAR(64) NOT NULL,
  issuer_id       VARCHAR(255) NOT NULL,
  generation      INT NOT NULL,
  cert_pem        LONGTEXT NOT NULL,
  key_storage_key VARCHAR(512) NOT NULL,
  created_at      VARCHAR(40) NOT NULL,
  not_after       VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, issuer_id),
  UNIQUE KEY uq_apple_ca_generation (tenant_id, generation)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE apple_issued_certificates (
  id                    VARCHAR(128) NOT NULL,
  tenant_id             VARCHAR(64) NOT NULL,
  device_id             VARCHAR(128) NULL,
  serial                VARCHAR(255) NOT NULL,
  issuer_id             VARCHAR(255) NOT NULL,
  certificate_chain_pem LONGTEXT NOT NULL,
  issued_at             VARCHAR(40) NOT NULL,
  expires_at            VARCHAR(40) NOT NULL,
  revoked_at            VARCHAR(40) NULL,
  udid                  VARCHAR(128) NOT NULL,
  serial_number         VARCHAR(255) NOT NULL,
  enrolled_user         TEXT NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_apple_issued_certificates_serial UNIQUE (serial),
  CONSTRAINT fk_apple_issued_certificates_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE apple_apns_requests (
  id                      VARCHAR(128) NOT NULL,
  tenant_id               VARCHAR(64) NOT NULL,
  apple_id                VARCHAR(255) NOT NULL,
  encrypted_key           LONGTEXT NOT NULL,
  state                   VARCHAR(32) NOT NULL,
  csr_der                 LONGBLOB NULL,
  plist                   LONGBLOB NULL,
  certificate_pem         LONGTEXT NULL,
  topic                   VARCHAR(512) NULL,
  fingerprint             VARCHAR(255) NULL,
  not_before              VARCHAR(40) NULL,
  not_after               VARCHAR(40) NULL,
  imported_by             TEXT NULL,
  imported_at             VARCHAR(40) NULL,
  created_by              TEXT NOT NULL,
  created_at              VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT chk_apple_apns_requests_state CHECK (
    (state = 'signed' AND csr_der IS NOT NULL AND plist IS NOT NULL
      AND certificate_pem IS NULL AND imported_at IS NULL)
    OR (state = 'imported' AND csr_der IS NULL AND plist IS NULL
      AND certificate_pem IS NOT NULL AND topic IS NOT NULL AND fingerprint IS NOT NULL
      AND not_before IS NOT NULL AND not_after IS NOT NULL AND imported_by IS NOT NULL
      AND imported_at IS NOT NULL)
  ),
  CONSTRAINT fk_apple_apns_requests_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Device actions
CREATE TABLE device_actions (
  id               VARCHAR(128) NOT NULL,
  tenant_id        VARCHAR(64) NOT NULL,
  device_id        VARCHAR(128) NOT NULL,
  action_type      VARCHAR(64) NOT NULL,
  parameters       LONGTEXT NOT NULL,
  encrypted_secret LONGTEXT NULL,
  requested_at     VARCHAR(40) NOT NULL,
  requested_by     LONGTEXT NULL,
  delivered_at     VARCHAR(40) NULL,
  acknowledged_at  VARCHAR(40) NULL,
  completed_at     VARCHAR(40) NULL,
  cancelled_at     VARCHAR(40) NULL,
  failed_at        VARCHAR(40) NULL,
  error            TEXT NULL,
  result           LONGTEXT NULL,
  state            VARCHAR(32) NOT NULL,
  version          INT NOT NULL DEFAULT 0,
  PRIMARY KEY (id),
  CONSTRAINT uq_device_actions_tenant_id UNIQUE (tenant_id, id),
  CONSTRAINT fk_device_actions_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  CONSTRAINT fk_device_actions_device FOREIGN KEY (tenant_id, device_id) REFERENCES devices (tenant_id, id),
  CONSTRAINT chk_device_actions_state CHECK (state IN ('queued','delivered','deferred','acknowledged','completed','failed','cancelled')),
  INDEX idx_device_actions_device (tenant_id, device_id, requested_at),
  INDEX idx_device_actions_type (tenant_id, device_id, action_type)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE ephemeral_values (
  kind       VARCHAR(64) NOT NULL,
  `key`      VARCHAR(255) NOT NULL,
  value      LONGBLOB NULL,
  expires_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (kind, `key`),
  INDEX ephemeral_values_expires (expires_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
