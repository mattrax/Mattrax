-- Custom management hostname per tenant. Nullable and unique: NULLs don't collide.
ALTER TABLE tenants ADD COLUMN management_host TEXT NULL;
CREATE UNIQUE INDEX uq_tenants_management_host ON tenants (management_host);
