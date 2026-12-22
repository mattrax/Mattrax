CREATE TABLE tenant_sso_domains (
  tenant_id VARCHAR(64) NOT NULL,
  domain    VARCHAR(255) NOT NULL,
  PRIMARY KEY (tenant_id, domain),
  INDEX idx_tenant_sso_domains_domain (domain),
  CONSTRAINT fk_tenant_sso_domains_tenant FOREIGN KEY (tenant_id) REFERENCES tenants (id)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin;
