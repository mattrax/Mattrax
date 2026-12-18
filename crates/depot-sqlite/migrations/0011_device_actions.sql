-- Platform-neutral device actions (SQLite).

CREATE TABLE device_actions (
  id               TEXT PRIMARY KEY,
  tenant_id        TEXT NOT NULL REFERENCES tenants(id),
  device_id        TEXT NOT NULL,
  platform         TEXT NOT NULL,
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
  error            TEXT NULL
);
CREATE INDEX idx_device_actions_device
  ON device_actions(tenant_id, device_id, requested_at);
CREATE INDEX idx_device_actions_type
  ON device_actions(tenant_id, device_id, action_type);

INSERT INTO device_actions
  (id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret,
   requested_at, requested_by, delivered_at, acknowledged_at, completed_at,
   cancelled_at, failed_at, error)
SELECT
  CASE
    WHEN d.unenroll_command_id IS NOT NULL THEN 'act_' || d.unenroll_command_id
    ELSE 'act_migrated_' || d.id
  END,
  d.tenant_id,
  d.id,
  'android',
  CASE WHEN d.unenroll_factory_reset != 0 THEN 'wipe' ELSE 'unenroll' END,
  '{}',
  NULL,
  COALESCE(d.unenroll_requested_at, d.unenroll_cancelled_at, dc.created_at, d.created_at),
  '{"kind":"account","email":"system@mattrax.invalid"}',
  d.unenroll_delivered_at,
  d.unenroll_acknowledged_at,
  COALESCE(d.unenroll_completed_at, CASE WHEN dc.state = 'completed' THEN dc.completed_at END),
  d.unenroll_cancelled_at,
  CASE WHEN dc.state = 'failed' THEN COALESCE(dc.completed_at, dc.created_at) END,
  CASE WHEN dc.state = 'failed' THEN dc.detail END
FROM devices d
LEFT JOIN device_commands dc
  ON dc.tenant_id = d.tenant_id AND dc.id = d.unenroll_command_id
WHERE d.unenroll_command_id IS NOT NULL
   OR d.unenroll_requested_at IS NOT NULL
   OR d.unenroll_delivered_at IS NOT NULL
   OR d.unenroll_acknowledged_at IS NOT NULL
   OR d.unenroll_completed_at IS NOT NULL
   OR d.unenroll_cancelled_at IS NOT NULL;

INSERT INTO device_actions
  (id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret,
   requested_at, requested_by, delivered_at, acknowledged_at, completed_at,
   cancelled_at, failed_at, error)
SELECT
  c.id,
  c.tenant_id,
  c.device_id,
  'apple',
  c.command_type,
  c.payload,
  NULL,
  c.created_at,
  '{"kind":"account","email":"system@mattrax.invalid"}',
  c.delivered_at,
  c.acknowledged_at,
  CASE WHEN lower(c.state) = 'acknowledged' THEN c.acknowledged_at END,
  NULL,
  CASE WHEN lower(c.state) IN ('error', 'notnow') THEN c.acknowledged_at END,
  CASE WHEN lower(c.state) IN ('error', 'notnow') THEN COALESCE(c.result, c.state) END
FROM apple_commands c
WHERE c.command_type IN ('unenroll', 'wipe');

DROP TABLE device_commands;

ALTER TABLE devices DROP COLUMN unenroll_command_id;
ALTER TABLE devices DROP COLUMN unenroll_factory_reset;
ALTER TABLE devices DROP COLUMN unenroll_requested_at;
ALTER TABLE devices DROP COLUMN unenroll_delivered_at;
ALTER TABLE devices DROP COLUMN unenroll_acknowledged_at;
ALTER TABLE devices DROP COLUMN unenroll_completed_at;
ALTER TABLE devices DROP COLUMN unenroll_cancelled_at;
