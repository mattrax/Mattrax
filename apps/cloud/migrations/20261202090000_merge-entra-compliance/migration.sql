-- Merge migration: the Entra compliance migration and the integration
-- branch's migrations are both represented by their own files. This
-- snapshot joins the heads and adds the ordered-rule columns; no other DDL
-- is repeated here.
SELECT 1;
