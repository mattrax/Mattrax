-- Android device management schema (MySQL 8).

CREATE TABLE IF NOT EXISTS android_policies (
  tenant_id  VARCHAR(64) NOT NULL,
  source_key VARCHAR(512) NOT NULL,
  policy_id  VARCHAR(64) NOT NULL,
  revision   TEXT NOT NULL,
  PRIMARY KEY (tenant_id, source_key),
  CONSTRAINT fk_android_policies_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS android_declarations (
  tenant_id      VARCHAR(64) NOT NULL,
  declaration_id VARCHAR(200) NOT NULL,
  token          VARCHAR(64) NOT NULL,
  content        LONGTEXT NOT NULL,
  created_at     VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, declaration_id, token),
  CONSTRAINT fk_android_declarations_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS android_manifests (
  tenant_id  VARCHAR(64) NOT NULL,
  token      VARCHAR(64) NOT NULL,
  manifest   LONGTEXT NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, token),
  CONSTRAINT fk_android_manifests_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS deployment_android (
  tenant_id      VARCHAR(64) NOT NULL,
  version        INT NOT NULL,
  manifest_token VARCHAR(64) NOT NULL,
  PRIMARY KEY (tenant_id, version),
  CONSTRAINT fk_deployment_android_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS tenant_domains (
  tenant_id VARCHAR(64) NOT NULL,
  domain    VARCHAR(255) NULL,
  PRIMARY KEY (tenant_id),
  CONSTRAINT uq_tenant_domains_domain UNIQUE (domain),
  CONSTRAINT fk_tenant_domains_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS enrollment_tokens (
  token_sha256 VARBINARY(64) NOT NULL,
  tenant_id    VARCHAR(64) NOT NULL,
  mode         VARCHAR(32) NULL,
  expires_at   VARCHAR(40) NOT NULL,
  consumed_at  VARCHAR(40) NULL,
  created_at   VARCHAR(40) NOT NULL,
  PRIMARY KEY (token_sha256),
  CONSTRAINT fk_enrollment_tokens_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS enrollment_sessions (
  id                     VARCHAR(128) NOT NULL,
  tenant_id              VARCHAR(64) NOT NULL,
  mode                   VARCHAR(32) NOT NULL,
  csr_public_key_sha256  VARCHAR(128) NOT NULL,
  pkce_challenge         VARCHAR(512) NOT NULL,
  state                  VARCHAR(512) NOT NULL,
  token_sha256           VARBINARY(64) NULL,
  email                  VARCHAR(320) NULL,
  code_sha256            VARBINARY(64) NULL,
  approver               VARCHAR(320) NULL,
  expires_at             VARCHAR(40) NOT NULL,
  approved_at            VARCHAR(40) NULL,
  consumed_at            VARCHAR(40) NULL,
  device_id              VARCHAR(128) NULL,
  certificate_id         VARCHAR(128) NULL,
  created_at             VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_enrollment_sessions_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_enrollment_sessions_token_key (token_sha256, csr_public_key_sha256)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS devices (
  id                       VARCHAR(128) NOT NULL,
  tenant_id                VARCHAR(64) NOT NULL,
  mode                     VARCHAR(32) NOT NULL,
  state                    VARCHAR(32) NOT NULL,
  user_unenroll_allowed    TINYINT NOT NULL,
  facts                    LONGTEXT NOT NULL,
  manifest_token           VARCHAR(64) NULL,
  last_status_token        VARCHAR(64) NULL,
  statuses                 LONGTEXT NOT NULL,
  last_error               TEXT NULL,
  current_certificate_id   VARCHAR(128) NULL,
  pending_certificate_id   VARCHAR(128) NULL,
  csr_public_key_sha256    VARCHAR(128) NULL,
  approved_by              VARCHAR(320) NULL,
  enrolled_at              VARCHAR(40) NOT NULL,
  last_check_in_at         VARCHAR(40) NULL,
  unenroll_command_id      VARCHAR(128) NULL,
  unenroll_factory_reset   TINYINT NOT NULL,
  unenroll_requested_at    VARCHAR(40) NULL,
  unenroll_delivered_at    VARCHAR(40) NULL,
  unenroll_acknowledged_at VARCHAR(40) NULL,
  unenroll_completed_at    VARCHAR(40) NULL,
  unenroll_cancelled_at    VARCHAR(40) NULL,
  created_at               VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_devices_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_devices_tenant_mode_state (tenant_id, mode, state)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS issued_certificates (
  id                     VARCHAR(128) NOT NULL,
  tenant_id              VARCHAR(64) NOT NULL,
  device_id              VARCHAR(128) NULL,
  serial                 VARCHAR(255) NOT NULL,
  issuer_id              VARCHAR(255) NOT NULL,
  kind                   VARCHAR(32) NOT NULL,
  certificate_chain_pem  LONGTEXT NOT NULL,
  csr_public_key_sha256  VARCHAR(128) NULL,
  issued_at              VARCHAR(40) NOT NULL,
  expires_at             VARCHAR(40) NOT NULL,
  activated_at           VARCHAR(40) NULL,
  retired_at             VARCHAR(40) NULL,
  revoked_at             VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_issued_certificates_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  CONSTRAINT uq_issued_certificates_issuer_serial UNIQUE (issuer_id, serial),
  INDEX idx_issued_certificates_issuer_serial (issuer_id, serial)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS device_commands (
  id              VARCHAR(128) NOT NULL,
  tenant_id       VARCHAR(64) NOT NULL,
  device_id       VARCHAR(128) NOT NULL,
  factory_reset   TINYINT NOT NULL,
  state           VARCHAR(32) NOT NULL,
  created_at      VARCHAR(40) NOT NULL,
  delivered_at    VARCHAR(40) NULL,
  acknowledged_at VARCHAR(40) NULL,
  completed_at    VARCHAR(40) NULL,
  detail          TEXT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_device_commands_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_device_commands_device_state (device_id, state)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS wake_rows (
  id         BIGINT NOT NULL AUTO_INCREMENT,
  tenant_id  VARCHAR(64) NOT NULL,
  device_id  VARCHAR(128) NOT NULL,
  reason     VARCHAR(64) NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  INDEX idx_wake_rows_device_id (device_id, id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS pki_state (
  `key`      VARCHAR(128) NOT NULL,
  value      LONGTEXT NOT NULL,
  updated_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (`key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS depot_leases (
  name       VARCHAR(128) NOT NULL,
  holder     VARCHAR(128) NOT NULL,
  expires_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (name)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
