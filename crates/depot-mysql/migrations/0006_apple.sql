-- Apple MDM schema (MySQL 8).

CREATE TABLE IF NOT EXISTS apple_devices (
  id               VARCHAR(128) NOT NULL,
  tenant_id        VARCHAR(64) NOT NULL,
  udid             VARCHAR(128) NOT NULL,
  enrollment_id    VARCHAR(128) NULL,
  serial_number    VARCHAR(255) NULL,
  device_name      VARCHAR(255) NULL,
  model            VARCHAR(255) NULL,
  model_identifier VARCHAR(255) NULL,
  product_name     VARCHAR(255) NULL,
  os_version       VARCHAR(128) NULL,
  build_version    VARCHAR(128) NULL,
  state            VARCHAR(32) NOT NULL,
  certificate_id   VARCHAR(128) NULL,
  topic            VARCHAR(512) NULL,
  push_token       LONGBLOB NULL,
  push_magic       VARCHAR(255) NULL,
  unlock_token     LONGBLOB NULL,
  bootstrap_token  LONGBLOB NULL,
  facts            LONGTEXT NOT NULL,
  manifest_token   VARCHAR(64) NULL,
  last_check_in_at VARCHAR(40) NULL,
  enrolled_at      VARCHAR(40) NULL,
  unenrolled_at    VARCHAR(40) NULL,
  created_at       VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_apple_devices_tenant_udid UNIQUE (tenant_id, udid),
  CONSTRAINT fk_apple_devices_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS apple_user_channels (
  tenant_id       VARCHAR(64) NOT NULL,
  device_id       VARCHAR(128) NOT NULL,
  user_id         VARCHAR(255) NOT NULL,
  enrollment_id   VARCHAR(128) NULL,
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

CREATE TABLE IF NOT EXISTS apple_enrollments (
  id           VARCHAR(128) NOT NULL,
  tenant_id    VARCHAR(64) NOT NULL,
  token_sha256 VARBINARY(64) NOT NULL,
  expires_at   VARCHAR(40) NOT NULL,
  max_devices  INT NULL,
  created_at   VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_apple_enrollments_token UNIQUE (token_sha256),
  CONSTRAINT fk_apple_enrollments_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS apple_scep_challenges (
  challenge_sha256 VARBINARY(64) NOT NULL,
  tenant_id        VARCHAR(64) NOT NULL,
  enrollment_id    VARCHAR(128) NOT NULL,
  expires_at       VARCHAR(40) NOT NULL,
  consumed_at      VARCHAR(40) NULL,
  created_at       VARCHAR(40) NOT NULL,
  PRIMARY KEY (challenge_sha256)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS apple_ca (
  tenant_id       VARCHAR(64) NOT NULL,
  issuer_id       VARCHAR(255) NOT NULL,
  generation      INT NOT NULL,
  cert_pem        LONGTEXT NOT NULL,
  key_storage_key VARCHAR(512) NOT NULL,
  created_at      VARCHAR(40) NOT NULL,
  not_after       VARCHAR(40) NOT NULL,
  retired_at      VARCHAR(40) NULL,
  is_current      TINYINT NOT NULL,
  PRIMARY KEY (tenant_id, issuer_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS apple_issued_certificates (
  id                    VARCHAR(128) NOT NULL,
  tenant_id             VARCHAR(64) NOT NULL,
  device_id             VARCHAR(128) NULL,
  serial                VARCHAR(255) NOT NULL,
  issuer_id             VARCHAR(255) NOT NULL,
  certificate_chain_pem LONGTEXT NOT NULL,
  issued_at             VARCHAR(40) NOT NULL,
  expires_at            VARCHAR(40) NOT NULL,
  revoked_at            VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_apple_issued_certificates_serial UNIQUE (serial),
  CONSTRAINT fk_apple_issued_certificates_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS apple_commands (
  id              VARCHAR(128) NOT NULL,
  tenant_id       VARCHAR(64) NOT NULL,
  device_id       VARCHAR(128) NOT NULL,
  user_id         VARCHAR(255) NULL,
  command_type    VARCHAR(128) NOT NULL,
  payload         LONGTEXT NOT NULL,
  state           VARCHAR(32) NOT NULL,
  created_at      VARCHAR(40) NOT NULL,
  delivered_at    VARCHAR(40) NULL,
  acknowledged_at VARCHAR(40) NULL,
  result          LONGTEXT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_apple_commands_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_apple_commands_device_state (tenant_id, device_id, state)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE IF NOT EXISTS apple_apns_requests (
  id                      VARCHAR(128) NOT NULL,
  tenant_id               VARCHAR(64) NOT NULL,
  apple_id                VARCHAR(255) NOT NULL,
  certificate_secret_name VARCHAR(128) NOT NULL,
  private_key_secret_name VARCHAR(128) NOT NULL,
  encrypted_key           LONGTEXT NOT NULL,
  csr_der                 LONGBLOB NOT NULL,
  link_id                 VARCHAR(255) NOT NULL,
  poll_token              VARCHAR(512) NOT NULL,
  verification_url        VARCHAR(1024) NOT NULL,
  state                   VARCHAR(32) NOT NULL,
  plist                   LONGBLOB NULL,
  topic                   VARCHAR(512) NULL,
  fingerprint             VARCHAR(255) NULL,
  not_before              VARCHAR(40) NULL,
  not_after               VARCHAR(40) NULL,
  certificate_version     INT NULL,
  private_key_version     INT NULL,
  created_at              VARCHAR(40) NOT NULL,
  updated_at              VARCHAR(40) NOT NULL,
  completed_at            VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_apple_apns_requests_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
