import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  BillingEntitlement,
  BillingUsage,
  HostedBillingSummaryRequest,
  HostedBillingUsageRequest,
} from "@mattrax/enterprise-domain";
import { BillingUrl } from "./billingHttp.ts";

const decodeEntitlement = Schema.decodeUnknownSync(BillingEntitlement);

describe("billing entitlement contract", () => {
  it("accepts the snapshot the services deployment pushes", () => {
    expect(
      decodeEntitlement({
        organizationId: "org-1",
        plan: "device",
        status: "canceled",
        revision: 7,
      }),
    ).toEqual({ organizationId: "org-1", plan: "device", status: "canceled", revision: 7 });
  });

  it("rejects revision 0 on the sender as well as the receiver", () => {
    expect(() =>
      decodeEntitlement({ organizationId: "org-1", plan: "free", status: null, revision: 0 }),
    ).toThrow();
  });

  it("rejects a non-integer revision", () => {
    expect(() =>
      decodeEntitlement({ organizationId: "org-1", plan: "free", status: null, revision: 1.5 }),
    ).toThrow();
  });
});

describe("hosted billing bodies", () => {
  const usage = { organizationId: "org-1", deviceCount: 4, devicesUsed: 5, tenantCount: 2 };

  it("decodes the summary body the application sends", () => {
    expect(
      Schema.decodeUnknownSync(HostedBillingSummaryRequest)({
        organizationId: "org-1",
        accountId: "account-1",
        organization: { id: "org-1", name: "Acme" },
        usage,
      }).usage,
    ).toEqual(usage);
  });

  it("allows the usage report to default devicesUsed at the receiver", () => {
    expect(
      Schema.decodeUnknownSync(BillingUsage)({
        organizationId: null,
        deviceCount: 4,
        tenantCount: 2,
      }),
    ).toEqual({ organizationId: null, deviceCount: 4, tenantCount: 2 });
  });

  it("requires a tenant on a usage report", () => {
    expect(() =>
      Schema.decodeUnknownSync(HostedBillingUsageRequest)({
        organizationId: null,
        deviceCount: 4,
        tenantCount: 2,
      }),
    ).toThrow();
  });

  it("keeps the checkout redirect quantity optional", () => {
    expect(Schema.decodeUnknownSync(BillingUrl)({ url: "https://billing.test" })).toEqual({
      url: "https://billing.test",
    });
  });
});
