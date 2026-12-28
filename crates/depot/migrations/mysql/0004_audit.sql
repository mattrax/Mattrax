-- The audit log (MySQL). Append-only: one row per event, with the filterable fields as
-- columns and the whole event as JSON in `data`. The `*_folded` columns hold the ASCII-lowercased
-- value, so case-insensitive filter terms compare exactly.
ALTER TABLE tenants ADD COLUMN audit_retention_days INT NOT NULL DEFAULT 90;

CREATE TABLE audit_events (
  tenant_id            VARCHAR(64) NOT NULL,
  id                   VARCHAR(64) NOT NULL,
  at                   VARCHAR(40) NOT NULL,
  kind                 VARCHAR(64) NOT NULL,
  outcome              VARCHAR(16) NOT NULL,
  actor_kind           VARCHAR(16) NOT NULL,
  actor_provider       TEXT NULL,
  actor_subject        VARCHAR(512) NULL,
  actor_subject_folded TEXT NULL,
  actor_email          TEXT NULL,
  actor_email_folded   TEXT NULL,
  credential           VARCHAR(16) NULL,
  actor_device_id      VARCHAR(64) NULL,
  actor_platform       VARCHAR(16) NULL,
  device_id            VARCHAR(64) NULL,
  platform             VARCHAR(16) NULL,
  deployment_id        VARCHAR(64) NULL,
  command_id           VARCHAR(64) NULL,
  secret_name          VARCHAR(255) NULL,
  ip                   BINARY(16) NULL,
  country              TEXT NULL,
  country_folded       TEXT NULL,
  summary              TEXT NOT NULL,
  summary_folded       TEXT NOT NULL,
  data                 LONGTEXT NOT NULL,
  PRIMARY KEY (tenant_id, id),
  CONSTRAINT fk_audit_events_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
CREATE INDEX audit_events_at ON audit_events (tenant_id, at, id);
CREATE INDEX audit_events_device ON audit_events (tenant_id, device_id, at);
CREATE INDEX audit_events_kind ON audit_events (tenant_id, kind, at);
CREATE INDEX audit_events_actor ON audit_events (tenant_id, actor_subject, at);

-- One row per tenant and session hint: records the first use of a session, so it is logged once.
CREATE TABLE audit_session_markers (
  tenant_id    VARCHAR(64) NOT NULL,
  session_hint VARCHAR(128) NOT NULL,
  created_at   VARCHAR(40) NOT NULL,
  PRIMARY KEY (tenant_id, session_hint),
  CONSTRAINT fk_audit_session_markers_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
