-- Merge migration: the Entra compliance migration and the integration
-- branch's migrations are both represented by their own files. This snapshot
-- joins the heads; the columns it adds are applied by the follow-up
-- ALTER TABLE migration, so no DDL is repeated here.
SELECT 1;
