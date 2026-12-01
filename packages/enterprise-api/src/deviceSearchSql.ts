import { and, eq, inArray, like, sql } from "drizzle-orm";
import type { SQL } from "drizzle-orm";
import type { EnterpriseDb, EnterpriseSchema } from "@mattrax/enterprise-backend";

/**
 * Prefix search hits for the fleet table, as one materialised id set.
 *
 * Each indexed column is its own range query, combined with UNION ALL so MySQL
 * materialises the (usually small) match set before joining back to `device`
 * by primary key. Expressed as one OR over `LIKE 'x%'`, the same columns make
 * MySQL pick a single tenant-leading index and re-check every row in the
 * tenant; the union keeps every branch on its own index. Duplicates are safe:
 * the outer `IN` is a membership test, so the result rows stay unique.
 *
 * Only name, serial and `dmIdentifier` are searched. The platform label,
 * status, groups, attributes, local accounts and formatted timestamps have no
 * tenant-leading prefix index; adding any of them (status included) makes the
 * optimizer abandon the index for a broad prefix and scan the tenant. Status
 * remains available as an explicit filter and in substring mode.
 *
 * @internal Exported for the opt-in MySQL plan test; not part of the service
 * contract.
 */
export const devicePrefixSearchCondition = (
  schema: EnterpriseSchema,
  db: Pick<EnterpriseDb, "select">,
  organizationId: string,
  pattern: string,
): SQL => {
  const branch = (condition: SQL) =>
    db
      .select({ id: schema.device.id })
      .from(schema.device)
      .where(and(eq(schema.device.organizationId, organizationId), condition));

  const hits = branch(like(schema.device.name, pattern))
    .unionAll(branch(like(schema.device.serial, pattern)))
    .unionAll(branch(like(schema.device.dmIdentifier, pattern)));

  const matched = hits.as("device_prefix_hits");

  return inArray(schema.device.id, db.select({ id: matched.id }).from(matched));
};

/**
 * The generated `device.search_document` normal form: lower-case and only
 * `[a-z0-9]`. The migration generates the column with the same rules, so the
 * FULLTEXT index and the query term agree.
 */
export const normalizeDeviceSearchText = (value: string) =>
  value.toLowerCase().replaceAll(/[^a-z0-9]+/g, "");

/** Indexed-match probe budget; see {@link isSelectiveFullTextMatchCount}. */
export const FULLTEXT_PROBE_LIMIT = 1_024;

/**
 * Whether a bounded FULLTEXT probe result should use the indexed union.
 * Zero means no device-text benefit; the limit and above is a broad term where
 * the ordered-name-index LIKE plan is faster.
 */
export const isSelectiveFullTextMatchCount = (count: number) =>
  count > 0 && count < FULLTEXT_PROBE_LIMIT;

/**
 * FULLTEXT predicate over the generated search document.
 *
 * FULLTEXT indexes cannot be tenant-leading, so the normalised organisation
 * id is a separate indexed column and the boolean query requires its token.
 * Another tenant's common word therefore cannot inflate this tenant's scan.
 * The phrase then matches the normalised term; punctuation and case are
 * already removed.
 *
 * The caller must still verify with the original `LIKE '%term%'` predicates:
 * ngram phrases can also match across concatenated columns, and the generated
 * column does not preserve separators.
 *
 * @internal Exported for the opt-in MySQL parity test; not part of the service
 * contract.
 */
export const deviceFullTextMatchCondition = (
  normalizedOrganizationId: string,
  normalized: string,
): SQL =>
  sql`(match(${sql.identifier("search_org")}, ${sql.identifier("search_document")}) against (${`+${normalizedOrganizationId} +"${normalized}"`} in boolean mode) and char_length(${normalized}) >= @@ngram_token_size)`;

/**
 * The indexed membership lookup used by invites.
 *
 * `account_email_unique` resolves the normalised address and the member unique
 * index `(account_id, organization_id)` resolves the tenant pair. The
 * comparison is case-insensitive because both columns use the deployment's
 * `utf8mb4_unicode_ci` / `0900_ai_ci` collation, which also covers rows
 * written before addresses were normalised.
 *
 * @internal Exported for the opt-in MySQL parity test; not part of the service
 * contract.
 */
export const invitationMemberExistsWhere = (
  schema: EnterpriseSchema,
  tenantId: string,
  email: string,
): SQL => and(eq(schema.member.organizationId, tenantId), eq(schema.account.email, email))!;
