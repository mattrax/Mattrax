-- Mattrax metadata schema (MySQL 8).
-- Squashed initial schema; existing databases must be deleted before upgrading.

-- Tenants, accounts and domains
CREATE TABLE tenants (
  id                VARCHAR(64) NOT NULL,
  name              VARCHAR(255) NOT NULL,
  latest_version    INT NOT NULL DEFAULT 0,
  active_version    INT NULL,
  created_at        VARCHAR(40) NOT NULL,
  deleted_at        VARCHAR(40) NULL,
  purge_started_at  VARCHAR(40) NULL,
  PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE tenant_accounts (
  tenant_id VARCHAR(64) NOT NULL,
  email     VARCHAR(320) NOT NULL,
  PRIMARY KEY (tenant_id, email),
  CONSTRAINT fk_tenant_accounts_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_tenant_accounts_email (email)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE tenant_domains (
  tenant_id VARCHAR(64) NOT NULL,
  domain    VARCHAR(255) NULL,
  PRIMARY KEY (tenant_id),
  CONSTRAINT uq_tenant_domains_domain UNIQUE (domain),
  CONSTRAINT fk_tenant_domains_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Logins, sessions and OAuth
CREATE TABLE logins (
  id         VARCHAR(64) NOT NULL,
  email      VARCHAR(320) NOT NULL,
  code_hmac  BLOB NOT NULL,
  attempts   INT NOT NULL DEFAULT 0,
  created_at VARCHAR(40) NOT NULL,
  expires_at VARCHAR(40) NOT NULL,
  used_at    VARCHAR(40) NULL,
  PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE sessions (
  id         VARCHAR(64) NOT NULL,
  email      VARCHAR(320) NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  expires_at VARCHAR(40) NOT NULL,
  revoked_at VARCHAR(40) NULL,
  kind       VARCHAR(16) NOT NULL DEFAULT 'oauth',
  principal  VARCHAR(16) NOT NULL DEFAULT 'account',
  client_id  VARCHAR(512) NOT NULL DEFAULT 'mttx-cli',
  scopes     VARCHAR(1024) NOT NULL DEFAULT 'account:read tenants:read tenants:write deployments:read deployments:write deployments:approve deployments:promote secrets:read secrets:write devices:read devices:manage enrollments:create apns:read apns:write offline_access',
  idp        VARCHAR(512) NULL,
  PRIMARY KEY (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE refresh_tokens (
  id            VARCHAR(64) NOT NULL,
  session_id    VARCHAR(64) NOT NULL,
  secret_sha256 BLOB NOT NULL,
  created_at    VARCHAR(40) NOT NULL,
  expires_at    VARCHAR(40) NOT NULL,
  used_at       VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_refresh_tokens_session FOREIGN KEY (session_id) REFERENCES sessions (id),
  INDEX idx_refresh_tokens_session_id (session_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE api_tokens (
  id            VARCHAR(64) NOT NULL,
  email         VARCHAR(320) NOT NULL,
  session_id    VARCHAR(64) NOT NULL,
  secret_sha256 BLOB NOT NULL,
  created_at    VARCHAR(40) NOT NULL,
  expires_at    VARCHAR(40) NOT NULL,
  last_used_at  VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_api_tokens_session FOREIGN KEY (session_id) REFERENCES sessions (id),
  INDEX idx_api_tokens_email (email),
  INDEX idx_api_tokens_session_id (session_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE passkeys (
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

CREATE TABLE oauth_clients (
  client_id     VARCHAR(512) NOT NULL,
  metadata      TEXT NOT NULL,
  redirect_uris TEXT NOT NULL,
  registered_ip VARCHAR(128) NULL,
  created_at    VARCHAR(40) NOT NULL,
  updated_at    VARCHAR(40) NOT NULL,
  PRIMARY KEY (client_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE oauth_requests (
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
  INDEX idx_oauth_requests_code_hash (code_hash(32)),
  INDEX idx_oauth_requests_device_code_hash (device_code_hash(32))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Deployments, secrets and files
CREATE TABLE deployments (
  tenant_id     VARCHAR(64) NOT NULL,
  version       INT NOT NULL,
  base_version  INT NULL,
  status        VARCHAR(16) NOT NULL,
  config_sha256 VARCHAR(64) NOT NULL,
  message       TEXT NULL,
  created_at    VARCHAR(40) NOT NULL,
  created_by    TEXT NOT NULL,
  approved_at   VARCHAR(40) NULL,
  approved_by   TEXT NULL,
  warnings      LONGTEXT NULL,
  PRIMARY KEY (tenant_id, version),
  CONSTRAINT chk_deployments_status CHECK (status IN ('pending', 'approved')),
  CONSTRAINT fk_deployments_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE deployment_accounts (
  tenant_id VARCHAR(64) NOT NULL,
  version   INT NOT NULL,
  email     VARCHAR(320) NOT NULL,
  PRIMARY KEY (tenant_id, version, email),
  CONSTRAINT fk_deployment_accounts_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE secret_versions (
  tenant_id  VARCHAR(64) NOT NULL,
  name       VARCHAR(255) NOT NULL,
  version    INT NOT NULL,
  envelope   LONGBLOB NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  deleted_at VARCHAR(40) NULL,
  PRIMARY KEY (tenant_id, name, version),
  CONSTRAINT fk_secret_versions_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Highest version ever allocated per secret. Version rows can be removed
-- when a secret is deleted, but their numbers are never handed out again.
CREATE TABLE secret_names (
  tenant_id    VARCHAR(64) NOT NULL,
  name         VARCHAR(255) NOT NULL,
  last_version INT NOT NULL,
  PRIMARY KEY (tenant_id, name),
  CONSTRAINT fk_secret_names_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE deployment_secret_refs (
  tenant_id  VARCHAR(64) NOT NULL,
  deployment INT NOT NULL,
  name       VARCHAR(255) NOT NULL,
  version    INT NOT NULL,
  PRIMARY KEY (tenant_id, deployment, name),
  CONSTRAINT fk_deployment_secret_refs_deployment
    FOREIGN KEY (tenant_id, deployment) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE files (
  tenant_id  VARCHAR(64) NOT NULL,
  sha256     VARCHAR(64) NOT NULL,
  size       BIGINT NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, sha256),
  CONSTRAINT fk_files_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE deployment_files (
  tenant_id VARCHAR(64) NOT NULL,
  version   INT NOT NULL,
  sha256    VARCHAR(64) NOT NULL,
  PRIMARY KEY (tenant_id, version, sha256),
  CONSTRAINT fk_deployment_files_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version),
  CONSTRAINT fk_deployment_files_file
    FOREIGN KEY (tenant_id, sha256) REFERENCES files (tenant_id, sha256)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Android policies, declarations, enrollment and devices
CREATE TABLE android_policies (
  tenant_id  VARCHAR(64) NOT NULL,
  source_key VARCHAR(512) NOT NULL,
  policy_id  VARCHAR(64) NOT NULL,
  revision   TEXT NOT NULL,
  PRIMARY KEY (tenant_id, source_key),
  CONSTRAINT fk_android_policies_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE android_declarations (
  tenant_id      VARCHAR(64) NOT NULL,
  declaration_id VARCHAR(200) NOT NULL,
  token          VARCHAR(64) NOT NULL,
  content        LONGTEXT NOT NULL,
  created_at     VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, declaration_id, token),
  CONSTRAINT fk_android_declarations_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE android_manifests (
  tenant_id  VARCHAR(64) NOT NULL,
  token      VARCHAR(64) NOT NULL,
  manifest   LONGTEXT NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, token),
  CONSTRAINT fk_android_manifests_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE deployment_android (
  tenant_id      VARCHAR(64) NOT NULL,
  version        INT NOT NULL,
  manifest_token VARCHAR(64) NOT NULL,
  PRIMARY KEY (tenant_id, version),
  CONSTRAINT fk_deployment_android_deployment
    FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE enrollment_tokens (
  token_sha256 VARBINARY(64) NOT NULL,
  tenant_id    VARCHAR(64) NOT NULL,
  mode         VARCHAR(32) NULL,
  expires_at   VARCHAR(40) NOT NULL,
  consumed_at  VARCHAR(40) NULL,
  created_at   VARCHAR(40) NOT NULL,
  PRIMARY KEY (token_sha256),
  CONSTRAINT fk_enrollment_tokens_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE enrollment_sessions (
  id                     VARCHAR(128) NOT NULL,
  tenant_id              VARCHAR(64) NOT NULL,
  mode                   VARCHAR(32) NOT NULL,
  device_public_key_spki VARCHAR(512) NOT NULL,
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
  INDEX idx_enrollment_sessions_token_key (token_sha256, device_public_key_spki(191))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE devices (
  id                       VARCHAR(128) NOT NULL,
  tenant_id                VARCHAR(64) NOT NULL,
  mode                     VARCHAR(32) NOT NULL,
  state                    VARCHAR(32) NOT NULL,
  facts                    LONGTEXT NOT NULL,
  manifest_token           VARCHAR(64) NULL,
  last_status_token        VARCHAR(64) NULL,
  statuses                 LONGTEXT NOT NULL,
  last_error               TEXT NULL,
  current_certificate_id   VARCHAR(128) NULL,
  pending_certificate_id   VARCHAR(128) NULL,
  device_public_key_spki   VARCHAR(512) NULL,
  request_sequence         BIGINT NOT NULL DEFAULT 0,
  approved_by              VARCHAR(320) NULL,
  enrolled_at              VARCHAR(40) NOT NULL,
  last_check_in_at         VARCHAR(40) NULL,
  created_at               VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_devices_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_devices_tenant_mode_state (tenant_id, mode, state),
  INDEX idx_devices_tenant_id (tenant_id, id),
  INDEX idx_devices_tenant_manifest_token (tenant_id, manifest_token)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE issued_certificates (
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
  INDEX idx_issued_certificates_tenant_device (tenant_id, device_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE wake_rows (
  id         BIGINT NOT NULL AUTO_INCREMENT,
  tenant_id  VARCHAR(64) NOT NULL,
  device_id  VARCHAR(128) NOT NULL,
  reason     VARCHAR(64) NOT NULL,
  created_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  INDEX idx_wake_rows_device_id (device_id, id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE pki_state (
  `key`      VARCHAR(128) NOT NULL,
  value      LONGTEXT NOT NULL,
  updated_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (`key`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE depot_leases (
  name       VARCHAR(128) NOT NULL,
  holder     VARCHAR(128) NOT NULL,
  expires_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (name)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Apple MDM
CREATE TABLE apple_devices (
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
  supervised       TINYINT NULL,
  enrollment_link_id VARCHAR(128) NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_apple_devices_tenant_udid UNIQUE (tenant_id, udid),
  CONSTRAINT fk_apple_devices_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_apple_devices_tenant_id (tenant_id, id),
  INDEX idx_apple_devices_certificate_id (certificate_id),
  INDEX idx_apple_devices_enrollment_link (tenant_id, enrollment_link_id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE apple_user_channels (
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

CREATE TABLE apple_enrollments (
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

CREATE TABLE apple_scep_challenges (
  challenge_sha256 VARBINARY(64) NOT NULL,
  tenant_id        VARCHAR(64) NOT NULL,
  enrollment_id    VARCHAR(128) NOT NULL,
  udid             VARCHAR(128) NOT NULL,
  serial_number    VARCHAR(255) NOT NULL,
  expires_at       VARCHAR(40) NOT NULL,
  consumed_at      VARCHAR(40) NULL,
  created_at       VARCHAR(40) NOT NULL,
  PRIMARY KEY (challenge_sha256)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE apple_ca (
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
  enrollment_id         VARCHAR(128) NOT NULL,
  udid                  VARCHAR(128) NOT NULL,
  serial_number         VARCHAR(255) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT uq_apple_issued_certificates_serial UNIQUE (serial),
  CONSTRAINT fk_apple_issued_certificates_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE apple_commands (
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

CREATE TABLE apple_apns_requests (
  id                      VARCHAR(128) NOT NULL,
  tenant_id               VARCHAR(64) NOT NULL,
  apple_id                VARCHAR(255) NOT NULL,
  encrypted_key           LONGTEXT NOT NULL,
  csr_der                 LONGBLOB NULL,
  state                   VARCHAR(32) NOT NULL,
  plist                   LONGBLOB NULL,
  certificate_pem         LONGTEXT NULL,
  topic                   VARCHAR(512) NULL,
  fingerprint             VARCHAR(255) NULL,
  not_before              VARCHAR(40) NULL,
  not_after               VARCHAR(40) NULL,
  created_by              TEXT NOT NULL,
  imported_by             TEXT NULL,
  created_at              VARCHAR(40) NOT NULL,
  updated_at              VARCHAR(40) NOT NULL,
  completed_at            VARCHAR(40) NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_apple_apns_requests_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

-- Device actions
CREATE TABLE device_actions (
  id               VARCHAR(128) NOT NULL,
  tenant_id        VARCHAR(64) NOT NULL,
  device_id        VARCHAR(128) NOT NULL,
  platform         VARCHAR(32) NOT NULL,
  action_type      VARCHAR(64) NOT NULL,
  parameters       LONGTEXT NOT NULL,
  encrypted_secret LONGTEXT NULL,
  requested_at     VARCHAR(40) NOT NULL,
  requested_by     LONGTEXT NOT NULL,
  delivered_at     VARCHAR(40) NULL,
  acknowledged_at  VARCHAR(40) NULL,
  completed_at     VARCHAR(40) NULL,
  cancelled_at     VARCHAR(40) NULL,
  failed_at        VARCHAR(40) NULL,
  error            TEXT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_device_actions_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX idx_device_actions_device (tenant_id, device_id, requested_at),
  INDEX idx_device_actions_type (tenant_id, device_id, action_type)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE tenant_service_links (
  tenant_id               VARCHAR(64) NOT NULL,
  link_id                 VARCHAR(128) NOT NULL,
  status                  VARCHAR(32) NOT NULL,
  encrypted_private_key   LONGBLOB NULL,
  next_private_key        LONGBLOB NULL,
  billing_status          VARCHAR(64) NULL,
  last_success_at         VARCHAR(40) NULL,
  last_error_code         VARCHAR(128) NULL,
  last_error_message      TEXT NULL,
  last_error_at           VARCHAR(40) NULL,
  apns_expiry_notice      VARCHAR(128) NULL,
  created_at              VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id),
  CONSTRAINT uq_tenant_service_links_link_id UNIQUE (link_id),
  CONSTRAINT fk_tenant_service_links_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE service_outbox (
  id              VARCHAR(128) NOT NULL,
  tenant_id       VARCHAR(64) NOT NULL,
  kind            VARCHAR(32) NOT NULL,
  payload         LONGTEXT NOT NULL,
  state           VARCHAR(32) NOT NULL,
  attempts        BIGINT NOT NULL DEFAULT 0,
  next_attempt_at VARCHAR(40) NOT NULL,
  locked_until    VARCHAR(40) NULL,
  expires_at      VARCHAR(40) NOT NULL,
  last_error      TEXT NULL,
  result          LONGTEXT NULL,
  completed_at    VARCHAR(40) NULL,
  created_at      VARCHAR(40) NOT NULL,
  PRIMARY KEY (id),
  CONSTRAINT fk_service_outbox_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id),
  INDEX service_outbox_due (state, next_attempt_at),
  INDEX service_outbox_tenant (tenant_id, state)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE tenant_sso_domains (
  tenant_id VARCHAR(64) NOT NULL,
  domain    VARCHAR(255) NOT NULL,
  PRIMARY KEY (tenant_id, domain),
  INDEX idx_tenant_sso_domains_domain (domain),
  CONSTRAINT fk_tenant_sso_domains_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;

CREATE TABLE ephemeral_values (
  kind       VARCHAR(64) NOT NULL,
  `key`      VARCHAR(255) NOT NULL,
  value      LONGBLOB NULL,
  expires_at VARCHAR(40) NOT NULL,
  PRIMARY KEY (kind, `key`),
  INDEX ephemeral_values_expires (expires_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
