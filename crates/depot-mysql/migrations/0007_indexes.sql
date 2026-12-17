-- Query-shape indexes and duplicate index cleanup (MySQL 8).

ALTER TABLE issued_certificates DROP INDEX idx_issued_certificates_issuer_serial;

CREATE INDEX idx_devices_tenant_id ON devices (tenant_id, id);
CREATE INDEX idx_devices_tenant_manifest_token ON devices (tenant_id, manifest_token);
CREATE INDEX idx_issued_certificates_tenant_device ON issued_certificates (tenant_id, device_id);

CREATE INDEX idx_apple_devices_tenant_id ON apple_devices (tenant_id, id);
CREATE INDEX idx_apple_devices_certificate_id ON apple_devices (certificate_id);
