import { Effect, Tracer } from "effect";
import { describe, expect, it } from "vitest";
import { makeServicesBillingService } from "./servicesBillingService.ts";

const summaryBody = {
  plan: "device",
  status: "active",
  billableDevices: 4,
  deviceLimit: 10,
  tenantLimit: 3,
  devicesUsed: 5,
  tenantsUsed: 1,
  overDeviceLimit: false,
  overTenantLimit: false,
  limitsConfigured: true,
  subscriptionId: null,
  periodEnd: null,
  cancelAtPeriodEnd: false,
  configured: true,
};

const service = (respond: () => Response = () => Response.json(summaryBody)) => {
  const captured: Array<{ url: string; body: unknown }> = [];

  const billing = makeServicesBillingService({
    url: "https://services.example",
    token: "services-token",
    origin: "https://app.example",
    fetch: async (input, init) => {
      const request = new Request(new URL(String(input), "https://services.example"), init);
      const text = await request.text();

      captured.push({ url: request.url, body: text ? JSON.parse(text) : undefined });

      return respond();
    },
  });

  return { billing, captured };
};

describe("services billing client", () => {
  it("names the billing operation span", async () => {
    const { billing } = service();
    const organization = { id: "org-1", name: "Acme" };
    const spans: Array<string> = [];
    const tracer = Tracer.make({
      span(options) {
        spans.push(options.name);

        return new Tracer.NativeSpan(options);
      },
    });

    await Effect.runPromise(
      Effect.provideService(
        billing.summary({
          organizationId: "org-1",
          accountId: "account-1",
          organization,
          usage: { organizationId: "org-1", deviceCount: 4, tenantCount: 2 },
        }),
        Tracer.Tracer,
        tracer,
      ),
    );

    expect(spans).toContain("BillingOperations.summary");
  });

  it("rejects a hosted usage report without an organization locally", async () => {
    const { billing, captured } = service();

    await expect(
      Effect.runPromise(billing.reportUsage({ deviceCount: 4, tenantCount: 2 })),
    ).rejects.toThrow("A usage report must name an organization.");
    expect(captured).toHaveLength(0);
  });

  it("reports both device counts and the tenant", async () => {
    const { billing, captured } = service(() => Response.json({ status: "ok" }));

    await Effect.runPromise(
      billing.reportUsage({ organizationId: "org-1", deviceCount: 4, tenantCount: 2 }),
    );

    expect(captured).toHaveLength(1);
    expect(captured[0]?.body).toEqual({
      organizationId: "org-1",
      deviceCount: 4,
      devicesUsed: 4,
      tenantCount: 2,
    });
  });

  it("sends only the organization projection the contract names", async () => {
    // SAFETY: the caller's tenant row is wider than the billing contract; the
    // client must project it rather than serialising extra columns.
    const organization = {
      id: "org-1",
      name: "Acme",
      slug: "acme",
      logo: "https://example.com/logo.png",
      metadata: { internal: true },
    };
    const { billing, captured } = service();

    await Effect.runPromise(
      billing.summary({
        organizationId: "org-1",
        accountId: "account-1",
        organization,
        usage: { organizationId: "org-1", deviceCount: 4, tenantCount: 2 },
      }),
    );

    expect(captured[0]?.body).toEqual({
      organizationId: "org-1",
      accountId: "account-1",
      organization: { id: "org-1", name: "Acme" },
      usage: { organizationId: "org-1", deviceCount: 4, devicesUsed: 4, tenantCount: 2 },
    });
  });
});
