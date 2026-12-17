-- Query-shape indexes and duplicate index cleanup (SQLite).

DROP INDEX IF EXISTS idx_issued_certificates_issuer_serial;

CREATE INDEX IF NOT EXISTS idx_devices_tenant_id ON devices(tenant_id, id);
CREATE INDEX IF NOT EXISTS idx_devices_tenant_manifest_token
  ON devices(tenant_id, manifest_token);
CREATE INDEX IF NOT EXISTS idx_issued_certificates_tenant_device
  ON issued_certificates(tenant_id, device_id);

CREATE INDEX IF NOT EXISTS idx_apple_devices_tenant_id ON apple_devices(tenant_id, id);
CREATE INDEX IF NOT EXISTS idx_apple_devices_certificate_id
  ON apple_devices(certificate_id);
