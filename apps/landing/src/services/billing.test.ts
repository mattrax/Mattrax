import { Effect, Layer } from "effect";
import * as fc from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import { linkBilling, type BillingResult } from "./billing";
import type { TenantLink } from "./link-store";
import { migratedDatabase, testServices } from "./test-d1";

const ORG = "org_contoso";
const USER = "user_owner";

/** One organisation with one link, in every hosting, subscription and heartbeat state. */
interface Case {
  readonly hosted: boolean;
  readonly subscribed: boolean;
  readonly devices: number;
  /** Whether the hosted link heartbeat recently enough to be billable. */
  readonly fresh: boolean;
}

const cases = fc.record({
  hosted: fc.boolean(),
  subscribed: fc.boolean(),
  devices: fc.integer({ min: 0, max: 12 }),
  fresh: fc.boolean(),
});

/** The table in billing.ts, written out independently of its code. */
const expectedStatus = ({ hosted, subscribed, devices, fresh }: Case) => {
  if (!hosted) return subscribed ? "active" : "lapsed";
  const billable = fresh ? Math.max(devices - 5, 0) : 0;
  if (billable === 0) return "free";
  return subscribed ? "active" : "none";
};

const billingFor = async (state: Case): Promise<BillingResult> => {
  const db = migratedDatabase();
  db.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?1, 'Owner', 'owner@example.com', 1, 0, 0)").run(USER);
  db.prepare("INSERT INTO organization (id, name, slug, createdAt) VALUES (?1, 'Contoso', 'contoso', 0)").run(ORG);
  if (state.subscribed) {
    db.prepare(
      "INSERT INTO subscription (id, plan, referenceId, stripeCustomerId, stripeSubscriptionId, status) VALUES ('sub_1', 'services-self-hosted', ?1, 'cus_1', NULL, 'active')",
    ).run(ORG);
  }
  const now = Math.floor(Date.now() / 1000);
  const publicKey = crypto.getRandomValues(new Uint8Array(32));
  db.prepare(
    `INSERT INTO tenant_links (id, organization_id, server_origin, tenant_id, tenant_name, public_key, hosted, status, approved_by, approved_at, last_heartbeat_at, active_devices, created_at)
     VALUES ('tl_1', ?1, 'https://pki.example.com', 'contoso', 'Contoso', ?2, ?3, 'active', ?4, 0, ?5, ?6, 0)`,
  ).run(ORG, publicKey, state.hosted ? 1 : 0, USER, state.fresh ? now : 0, state.devices);
  const link = { id: "tl_1", organizationId: ORG, hosted: state.hosted } as unknown as TenantLink;
  const services = testServices(db);
  return Effect.runPromise(
    linkBilling(link).pipe(Effect.provide(services as Layer.Layer<never>)) as Effect.Effect<BillingResult, never, never>,
  );
};

describe("linkBilling", () => {
  it("bills every link by the table, and offers a billing URL only when a subscription is needed", async () => {
    await fc.assert(
      fc.asyncProperty(cases, async (state) => {
        const result = await billingFor(state);
        expect(result.billing_status).toBe(expectedStatus(state));
        const needsSubscription = result.billing_status === "none" || result.billing_status === "lapsed";
        expect(result.billing_url !== undefined).toBe(needsSubscription);
      }),
      { numRuns: 60 },
    );
  });
});
