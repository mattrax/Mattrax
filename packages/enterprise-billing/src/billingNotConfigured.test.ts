import { Effect } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { makeStripeBillingService } from "./billingService.ts";
import { makeRemoteBillingService } from "./remoteBillingService.ts";

const organization = { id: "org-1", name: "Acme" };

const portalInput = {
  tenantId: "tenant-1",
  organization,
  returnUrl: null,
};

describe("billing not configured", () => {
  it("returns EnterpriseNotConfigured when hosted billing has no Stripe client", async () => {
    const billing = makeStripeBillingService({
      db: {} as never,
      origin: "https://app.example",
    });

    await expect(Effect.runPromise(billing.portal(portalInput))).rejects.toMatchObject({
      _tag: "EnterpriseNotConfigured",
      message: "Billing is not configured for this deployment.",
    });
  });

  it("preserves EnterpriseNotConfigured from a remote 503", async () => {
    const billing = makeRemoteBillingService({
      url: "https://services.example",
      licenseKey: "license",
      origin: "https://app.example",
      httpClient: HttpClient.make((request) =>
        Effect.succeed(
          HttpClientResponse.fromWeb(
            request,
            new Response(
              JSON.stringify({ message: "Billing is not configured for this deployment." }),
              { status: 503, headers: { "content-type": "application/json" } },
            ),
          ),
        ),
      ),
    });

    await expect(Effect.runPromise(billing.portal(portalInput))).rejects.toMatchObject({
      _tag: "EnterpriseNotConfigured",
      message: "Billing is not configured for this deployment.",
    });
  });

  it("keeps a remote 502 as an upstream Stripe failure", async () => {
    const billing = makeRemoteBillingService({
      url: "https://services.example",
      licenseKey: "license",
      origin: "https://app.example",
      httpClient: HttpClient.make((request) =>
        Effect.succeed(
          HttpClientResponse.fromWeb(
            request,
            new Response(JSON.stringify({ message: "Stripe is unavailable." }), {
              status: 502,
              headers: { "content-type": "application/json" },
            }),
          ),
        ),
      ),
    });

    await expect(Effect.runPromise(billing.portal(portalInput))).rejects.toMatchObject({
      _tag: "EnterpriseStripeError",
      message: "Stripe is unavailable.",
    });
  });
});
