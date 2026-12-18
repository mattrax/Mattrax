-- Platform-neutral device actions (MySQL 8).

CREATE TABLE IF NOT EXISTS device_actions (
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

INSERT INTO device_actions
  (id, tenant_id, device_id, platform, action_type, parameters, encrypted_secret,
   requested_at, requested_by, delivered_at, acknowledged_at, completed_at,
   cancelled_at, failed_at, error)
SELECT
  CASE
    WHEN d.unenroll_command_id IS NOT NULL THEN CONCAT('act_', d.unenroll_command_id)
    ELSE CONCAT('act_migrated_', d.id)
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
