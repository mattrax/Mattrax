-- The audit log (SQLite). Append-only: one row per event, with the filterable fields as
-- columns and the whole event as JSON in `data`. The `*_folded` columns hold the ASCII-lowercased
-- value, so case-insensitive filter terms compare exactly.
ALTER TABLE tenants ADD COLUMN audit_retention_days INTEGER NOT NULL DEFAULT 90;

CREATE TABLE audit_events (
  tenant_id            TEXT NOT NULL REFERENCES tenants(id),
  id                   TEXT NOT NULL,
  at                   TEXT NOT NULL,
  kind                 TEXT NOT NULL,
  outcome              TEXT NOT NULL,
  actor_kind           TEXT NOT NULL,
  actor_provider       TEXT NULL,
  actor_subject        TEXT NULL,
  actor_subject_folded TEXT NULL,
  actor_email          TEXT NULL,
  actor_email_folded   TEXT NULL,
  credential           TEXT NULL,
  actor_device_id      TEXT NULL,
  actor_platform       TEXT NULL,
  device_id            TEXT NULL,
  platform             TEXT NULL,
  deployment_id        TEXT NULL,
  command_id           TEXT NULL,
  secret_name          TEXT NULL,
  ip                   BLOB NULL,
  country              TEXT NULL,
  country_folded       TEXT NULL,
  summary              TEXT NOT NULL,
  summary_folded       TEXT NOT NULL,
  data                 TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX audit_events_at ON audit_events (tenant_id, at, id);
CREATE INDEX audit_events_device ON audit_events (tenant_id, device_id, at);
CREATE INDEX audit_events_kind ON audit_events (tenant_id, kind, at);
CREATE INDEX audit_events_actor ON audit_events (tenant_id, actor_subject, at);

-- One row per tenant and session hint: records the first use of a session, so it is logged once.
CREATE TABLE audit_session_markers (
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  session_hint TEXT NOT NULL,
  created_at   TEXT NOT NULL,
  PRIMARY KEY (tenant_id, session_hint)
);
