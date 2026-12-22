CREATE TABLE tenant_sso_domains (
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  domain    TEXT NOT NULL,
  PRIMARY KEY (tenant_id, domain)
);
CREATE INDEX idx_tenant_sso_domains_domain ON tenant_sso_domains(domain);
