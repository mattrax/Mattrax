import { Effect, Tracer } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import type { BillingOperations } from "./billingService.ts";
import { makeStripeBillingService } from "./billingService.ts";
import { makeRemoteBillingService } from "./remoteBillingService.ts";
import { makeServicesBillingService } from "./servicesBillingService.ts";

const origin = "https://app.example";
const organization = { id: "org-1", name: "Acme" };
const usage = { organizationId: "org-1", deviceCount: 2, tenantCount: 1 };

/** One representative call per operation, whatever its result. */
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

const expectNamedSpans = async (billing: BillingOperations) => {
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
};

const unavailableHttpClient = HttpClient.make((request) =>
  Effect.succeed(
    HttpClientResponse.fromWeb(
      request,
      new Response(JSON.stringify({ message: "Billing is unavailable." }), {
        status: 503,
        headers: { "content-type": "application/json" },
      }),
    ),
  ),
);

describe("billing operation spans", () => {
  it("names every Stripe billing operation", async () => {
    await expectNamedSpans(
      makeStripeBillingService({
        // SAFETY: this test only checks the span wrapper; operations fail
        // before reaching a complete database.
        db: {} as never,
        origin,
      }),
    );
  });

  it("names every services billing operation", async () => {
    await expectNamedSpans(
      makeServicesBillingService({
        url: "https://services.example",
        token: "services-token",
        origin,
        fetch: async () => Response.json({}),
      }),
    );
  });

  it("names every remote billing operation", async () => {
    await expectNamedSpans(
      makeRemoteBillingService({
        url: "https://services.example",
        licenseKey: "license",
        origin,
        httpClient: unavailableHttpClient,
      }),
    );
  });
});
