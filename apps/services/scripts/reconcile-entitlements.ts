import { Effect } from "effect";
import { d1HttpConfigFromEnv, d1Query } from "@mattrax/cloud-services/d1-http";
import { entitlementTargetProblem, makeEntitlementSync } from "@mattrax/enterprise-billing";

/**
 * Promote legacy revision-0 rows and repush every tenant entitlement.
 *
 * Run after the D1 import, after old services instances have drained, and
 * after the revision-aware Cloud receiver is live:
 *
 *   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
 *   MATTRAX_CLOUD_URL=… SERVICES_TOKEN=… \
 *     pnpm --filter @mattrax/services entitlements:reconcile
 *
 * Repushing every row makes the command retry-safe: a failed HTTP push can be
 * repaired by running it again, and equal revisions remain no-ops at the
 * receiver.
 */

const d1 = d1HttpConfigFromEnv();
const cloudUrl = process.env.MATTRAX_CLOUD_URL?.trim();
const servicesToken = process.env.SERVICES_TOKEN?.trim();
const allowInsecureCloudUrl = /^(1|true|yes|on)$/i.test(
  process.env.MATTRAX_ALLOW_INSECURE_CLOUD_URL?.trim() ?? "",
);

if (!d1 || !cloudUrl || !servicesToken) {
  console.error(
    "CLOUDFLARE_ACCOUNT_ID, CLOUDFLARE_API_TOKEN, MATTRAX_SERVICES_D1_ID, MATTRAX_CLOUD_URL and SERVICES_TOKEN are required",
  );
  process.exit(1);
}

if (allowInsecureCloudUrl && process.env.MATTRAX_CLOUD?.trim() === "true") {
  console.error(
    "MATTRAX_ALLOW_INSECURE_CLOUD_URL must not be enabled for a MATTRAX_CLOUD deployment",
  );
  process.exit(1);
}

const targetProblem = entitlementTargetProblem(
  cloudUrl,
  allowInsecureCloudUrl ? { allowInsecureHttp: "development-only" } : {},
);

if (targetProblem) {
  console.error(targetProblem);
  process.exit(1);
}

const text = (value: unknown): string | undefined =>
  typeof value === "string" && value.trim() ? value : undefined;

const sync = makeEntitlementSync({
  url: cloudUrl,
  token: servicesToken,
  ...(allowInsecureCloudUrl ? { allowInsecureHttp: "development-only" as const } : {}),
  fetch: globalThis.fetch,
});

const select = async () =>
  d1Query(
    d1,
    "SELECT tenant_id, plan, status, entitlement_revision FROM services_subscription ORDER BY tenant_id",
  );

const before = await select();
let promoted = 0;

for (const row of before.rows) {
  if (Number(row.entitlement_revision ?? 0) !== 0) continue;

  const tenantId = text(row.tenant_id);

  if (!tenantId) continue;

  const result = await d1Query(
    d1,
    "UPDATE services_subscription SET entitlement_revision = 1, updated_at = ? WHERE tenant_id = ? AND entitlement_revision = 0",
    [Date.now(), tenantId],
  );

  if (result.changes > 0) promoted += 1;
}

const after = await select();

for (const row of after.rows) {
  const tenantId = text(row.tenant_id);
  const plan = text(row.plan);
  const status = text(row.status);
  const revision = Number(row.entitlement_revision ?? 0);

  if (!tenantId || !plan || !status) continue;

  if (revision === 0)
    throw new Error(
      `Billing entitlement reconciliation left a revision-0 subscription for ${tenantId}.`,
    );

  await Effect.runPromise(sync({ organizationId: tenantId, plan, status, revision }));
}

console.log(
  `Reconciled ${after.rows.length} tenant entitlements; promoted ${promoted} revision-0 rows.`,
);
