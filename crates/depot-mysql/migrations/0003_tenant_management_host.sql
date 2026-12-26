-- Custom management hostname per tenant. Nullable and unique: NULLs don't collide.
ALTER TABLE tenants
  ADD COLUMN management_host VARCHAR(255) NULL,
  ADD CONSTRAINT uq_tenants_management_host UNIQUE (management_host);
