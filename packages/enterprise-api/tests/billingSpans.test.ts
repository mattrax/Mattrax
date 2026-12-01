import { Effect, Tracer } from "effect";
import { describe, expect, it } from "vitest";
import { makeLocalBillingOperations } from "@mattrax/enterprise-api";
import type { BillingOperations } from "@mattrax/enterprise-billing";
import { makeDb } from "./helpers.js";

const organization = { id: "org-1", name: "Acme" };
const usage = { organizationId: "org-1", deviceCount: 2, tenantCount: 1 };

const calls = (billing: BillingOperations) => ({
  summary: () =>
    billing.summary({
      organizationId: "org-1",
      accountId: "account-1",
      organization,
      usage,
    }),
  portal: () => billing.portal({ tenantId: "tenant-1", organization }),
  checkout: () => billing.checkout({ tenantId: "tenant-1", organization, request: {}, usage }),
  invoices: () => billing.invoices({ organization }),
  reportUsage: () => billing.reportUsage(usage),
  renameTenant: () => billing.renameTenant({ tenantId: "tenant-1", name: "Acme" }),
  preflightTenantDeletion: () => billing.preflightTenantDeletion({ tenantId: "tenant-1" }),
  cancelTenant: () => billing.cancelTenant({ tenantId: "tenant-1" }),
});

describe("self-hosted billing operation spans", () => {
  it("names every local billing operation", async () => {
    const billing = makeLocalBillingOperations({ db: makeDb() });

    for (const [name, call] of Object.entries(calls(billing))) {
      const spans: Array<string> = [];
      const tracer = Tracer.make({
        span(options) {
          spans.push(options.name);

          return new Tracer.NativeSpan(options);
        },
      });

      await Effect.runPromise(Effect.provideService(Effect.exit(call()), Tracer.Tracer, tracer));

      expect(spans, name).toContain(`BillingOperations.${name}`);
    }
  });
});
