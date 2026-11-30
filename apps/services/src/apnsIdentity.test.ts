import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { Effect, Layer } from "effect";
import { sql } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { pemEncode } from "../../../packages/crypto/src/crypto.ts";
import { createApnsCsrDer } from "@mattrax/apns";
import {
  createTestApnsCertificate,
  createTestApnsKeys,
} from "../../../packages/apns/src/tests/helpers.ts";
import { ServicesDbService, servicesSchema } from "@mattrax/enterprise-billing";
import { makeServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import type { ServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import { createServicesHandler } from "./app.ts";
import type { ServicesAppConfig } from "./app.ts";

const licenseKey = "mtx_lic_apns_identity_test";
const origin = "https://deploy.example";
const now = new Date("2026-12-01T00:00:00Z");
const fixtureCsr = readFileSync(
  new URL("../../../packages/apns/src/tests/fixtures/apns-csr.base64", import.meta.url),
  "utf8",
).trim();

const hash = (value: string) => createHash("sha256").update(value).digest("hex");

const createVendor = async (
  options: {
    readonly keyPair?: CryptoKeyPair;
    readonly notBefore?: Date;
    readonly notAfter?: Date;
  } = {},
) => {
  const keyPair = options.keyPair ?? (await createTestApnsKeys());
  const certificate = await createTestApnsCertificate({
    keyPair,
    topic: "com.apple.mgmt.External.vendor",
    commonName: "APNs Vendor",
    organization: "Mattrax",
    notBefore: options.notBefore ?? new Date(now.getTime() - 60_000),
    notAfter: options.notAfter ?? new Date(now.getTime() + 365 * 86_400_000),
  });

  return {
    keyPair,
    certificatePem: certificate.pem,
    privateKeyPem: pemEncode(
      "PRIVATE KEY",
      await crypto.subtle.exportKey("pkcs8", keyPair.privateKey),
    ),
  };
};



describe("services APNs identity routes", () => {
  let fixture: ServicesTestDatabase;
  let vendor: Awaited<ReturnType<typeof createVendor>>;

  const handlerFor = (overrides: Partial<ServicesAppConfig> = {}) =>
    createServicesHandler({
      dbLayer: Layer.succeed(ServicesDbService, fixture.db),
      servicesToken: "services-token",
      postHogProxy: { enabled: false },
      apnsIdentity: {
        vendorCertificatePem: vendor.certificatePem,
        vendorPrivateKeyPem: vendor.privateKeyPem,
        rateLimit: 5,
        rateLimitWindowSeconds: 60,
        now: () => now,
        allowSelfSignedVendor: true,
      },
      ...overrides,
    }).handler;

  const post = (
    handler: (request: Request) => Promise<Response>,
    path: string,
    body: unknown,
    authorization = `Bearer ${licenseKey}`,
  ) =>
    handler(
      new Request(`https://services.test${path}`, {
        method: "POST",
        headers: { authorization, "content-type": "application/json" },
        body: JSON.stringify(body),
      }),
    );

  const seedLicense = async (
    overrides: Partial<typeof servicesSchema.deploymentLicense.$inferInsert> = {},
  ) => {
    await Effect.runPromise(
      fixture.db.insert(servicesSchema.deploymentLicense).values({
        id: "lic_1",
        name: "Acme Self-hosted",
        licenseKeyHash: hash(licenseKey),
        licenseKeyPrefix: licenseKey.slice(0, 16),
        plan: "device",
        status: null,
        deviceCount: 4,
        tenantCount: 2,
        cancelAtPeriodEnd: false,
        createdAt: now,
        updatedAt: now,
        ...overrides,
      }),
    );
  };

  const approve = async () => {
    await Effect.runPromise(
      fixture.db.insert(servicesSchema.apnsIdentityApproval).values({
        licenseId: "lic_1",
        approvedAt: now,
        approvedBy: "ops@mattrax.test",
        note: "support ticket 1003",
        revokedAt: null,
        createdAt: now,
        updatedAt: now,
      }),
    );
  };

  const activeLicense = () =>
    seedLicense({
      status: "active",
      stripeSubscriptionId: "sub_1",
      periodEnd: new Date(now.getTime() + 30 * 86_400_000),
    });

  const csrBody = {
    origin,
    csr: fixtureCsr,
    organization: "Acme",
    organizationalUnit: "tenant-fixture",
  };

  const anotherCsr = async () => {
    const keyPair = await createTestApnsKeys();
    const der = await createApnsCsrDer(keyPair, {
      organization: "Acme",
      organizationalUnit: "tenant-fixture",
    });

    return { ...csrBody, csr: Buffer.from(new Uint8Array(der)).toString("base64") };
  };

  beforeEach(async () => {
    fixture = await makeServicesTestDatabase();
    vendor = await createVendor();
  });

  afterEach(async () => {
    await fixture.dispose();
  });

  it("rejects an unauthenticated request", async () => {
    await activeLicense();
    await approve();

    const response = await post(handlerFor(), "/v1/apns/identity/csr", csrBody, "Bearer wrong");

    expect(response.status).toBe(401);
  });

  it("rejects an oversized request body before parsing JSON", async () => {
    await activeLicense();
    await approve();

    const response = await post(handlerFor(), "/v1/apns/identity/csr", {
      ...csrBody,
      csr: "A".repeat(40 * 1_024),
    });

    expect(response.status).toBe(400);
  });

  it("requires an active subscription before issuing", async () => {
    await seedLicense();
    await approve();

    const handler = handlerFor();
    const status = await post(handler, "/v1/apns/identity/status", { origin });
    expect(status.status).toBe(200);
    await expect(status.json()).resolves.toMatchObject({
      available: true,
      state: "not_subscribed",
      subscription: { active: false },
    });

    const response = await post(handler, "/v1/apns/identity/csr", csrBody);
    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ state: "not_subscribed" });
  });

  it("reports and enforces pending approval", async () => {
    await activeLicense();

    const handler = handlerFor();
    const status = await post(handler, "/v1/apns/identity/status", { origin });
    await expect(status.json()).resolves.toMatchObject({
      available: true,
      state: "pending_approval",
    });

    const response = await post(handler, "/v1/apns/identity/csr", csrBody);
    expect(response.status).toBe(409);
    await expect(response.json()).resolves.toMatchObject({ state: "pending_approval" });
  });

  it("issues a vendor-signed plist idempotently", async () => {
    await activeLicense();
    await approve();

    const handler = handlerFor();
    const first = await post(handler, "/v1/apns/identity/csr", csrBody);

    expect(first.status).toBe(200);
    const issued = (await first.json()) as { requestId: string; plist: string };

    expect(issued.requestId).toMatch(/^apns_[0-9a-f]{32}$/);
    expect(atob(issued.plist)).toContain("PushCertSignature");
    expect(first.headers.get("cache-control")).toBe("no-store");

    const second = await post(handler, "/v1/apns/identity/csr", csrBody);

    expect(second.status).toBe(200);
    await expect(second.json()).resolves.toEqual(issued);

    const rows = await fixture.all<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_apns_identity_request`,
    );

    expect(rows[0]?.count).toBe(1);
  });

  it("rate-limits signing requests per licence", async () => {
    await activeLicense();
    await approve();

    const handler = handlerFor({
      apnsIdentity: {
        vendorCertificatePem: vendor.certificatePem,
        vendorPrivateKeyPem: vendor.privateKeyPem,
        rateLimit: 1,
        rateLimitWindowSeconds: 60,
        now: () => now,
        allowSelfSignedVendor: true,
      },
    });

    const first = await post(handler, "/v1/apns/identity/csr", csrBody);
    expect(first.status).toBe(200);
    // The same CSR is an idempotent retry and does not charge the window.
    expect((await post(handler, "/v1/apns/identity/csr", csrBody)).status).toBe(200);

    const limited = await post(handler, "/v1/apns/identity/csr", await anotherCsr());

    expect(limited.status).toBe(429);
    await expect(limited.json()).resolves.toMatchObject({ state: "error" });
  });

  it("does not return or log the vendor private key", async () => {
    await activeLicense();
    await approve();

    const response = await post(handlerFor(), "/v1/apns/identity/csr", csrBody);
    const text = await response.text();

    expect(response.status).toBe(200);
    expect(text).not.toContain("PRIVATE KEY");
    expect(text).not.toContain(vendor.privateKeyPem.slice(40, 120));
    expect(text).not.toContain('"d"');

    // The route has no logging path at all; keep it that way so a future error
    // branch cannot print the signing configuration.
    const source = readFileSync(new URL("./apnsIdentity.ts", import.meta.url), "utf8");
    expect(source).not.toMatch(/console\.(?:log|warn|error|info|debug)/);
  });

  it("returns a signing failure without leaking the key", async () => {
    await activeLicense();
    await approve();

    const response = await post(
      handlerFor({
        apnsIdentity: {
          vendorCertificatePem: vendor.certificatePem,
          vendorPrivateKeyPem: "-----BEGIN PRIVATE KEY-----\ninvalid\n-----END PRIVATE KEY-----",
          rateLimit: 5,
          rateLimitWindowSeconds: 60,
          now: () => now,
          allowSelfSignedVendor: true,
        },
      }),
      "/v1/apns/identity/csr",
      csrBody,
    );

    expect(response.status).toBe(503);
    const text = await response.text();

    expect(JSON.parse(text)).toMatchObject({ state: "error" });
    expect(text).not.toContain("invalid");
  });

  it("requires a future non-null period end", async () => {
    await seedLicense({ status: "active" });
    await approve();

    const response = await post(handlerFor(), "/v1/apns/identity/status", { origin });
    const status = (await response.json()) as { state: string; subscription: { active: boolean } };

    expect(status.state).toBe("not_subscribed");
    expect(status.subscription.active).toBe(false);
  });

  it("reports a revoked approval", async () => {
    await activeLicense();
    await approve();
    await Effect.runPromise(
      fixture.db
        .update(servicesSchema.apnsIdentityApproval)
        .set({ revokedAt: now, revokedBy: "ops@mattrax.test", revokedNote: "offboarded" })
        .where(sql`license_id = 'lic_1'`),
    );

    const response = await post(handlerFor(), "/v1/apns/identity/status", { origin });

    await expect(response.json()).resolves.toMatchObject({
      state: "revoked",
      approval: { approvedAt: now.toISOString(), revokedAt: now.toISOString() },
    });
  });

  it("reports an expired vendor certificate", async () => {
    await activeLicense();
    await approve();
    const expired = await createVendor({
      notBefore: new Date(now.getTime() - 10 * 86_400_000),
      notAfter: new Date(now.getTime() - 86_400_000),
    });

    const response = await post(
      handlerFor({
        apnsIdentity: {
          vendorCertificatePem: expired.certificatePem,
          vendorPrivateKeyPem: expired.privateKeyPem,
          now: () => now,
          allowSelfSignedVendor: true,
        },
      }),
      "/v1/apns/identity/status",
      { origin },
    );

    await expect(response.json()).resolves.toMatchObject({ state: "expired" });
  });

  it("rejects a licence used from a different origin", async () => {
    await seedLicense({
      status: "active",
      periodEnd: new Date(now.getTime() + 86_400_000),
      origin: "https://other.example",
    });
    await approve();

    const response = await post(handlerFor(), "/v1/apns/identity/status", { origin });

    expect(response.status).toBe(403);
  });

  it("rejects a combined certificate and private key PEM", async () => {
    await activeLicense();
    await approve();
    const combined = `${vendor.certificatePem}\n${vendor.privateKeyPem}`;

    const response = await post(
      handlerFor({
        apnsIdentity: {
          vendorCertificatePem: combined,
          vendorPrivateKeyPem: vendor.privateKeyPem,
          now: () => now,
          allowSelfSignedVendor: true,
        },
      }),
      "/v1/apns/identity/status",
      { origin },
    );
    const text = await response.text();

    expect(text).not.toContain("PRIVATE KEY");
    expect(JSON.parse(text)).toMatchObject({ state: "error" });
  });

  it("rejects a vendor certificate whose key does not match", async () => {
    await activeLicense();
    await approve();
    const other = await createVendor();

    const response = await post(
      handlerFor({
        apnsIdentity: {
          vendorCertificatePem: vendor.certificatePem,
          vendorPrivateKeyPem: other.privateKeyPem,
          now: () => now,
          allowSelfSignedVendor: true,
        },
      }),
      "/v1/apns/identity/status",
      { origin },
    );

    await expect(response.json()).resolves.toMatchObject({ state: "error" });
  });

  it("re-signs a stored request after vendor certificate rotation", async () => {
    await activeLicense();
    await approve();

    const first = await post(handlerFor(), "/v1/apns/identity/csr", csrBody);
    const firstBody = (await first.json()) as {
      plist: string;
      signature: string;
      certificateChain: string;
    };

    const rotated = await createVendor();
    const second = await post(
      handlerFor({
        apnsIdentity: {
          vendorCertificatePem: rotated.certificatePem,
          vendorPrivateKeyPem: rotated.privateKeyPem,
          now: () => now,
          allowSelfSignedVendor: true,
        },
      }),
      "/v1/apns/identity/csr",
      csrBody,
    );
    const secondBody = (await second.json()) as {
      plist: string;
      signature: string;
      certificateChain: string;
    };

    expect(second.status).toBe(200);
    expect(secondBody.signature).not.toBe(firstBody.signature);
    expect(secondBody.certificateChain).toContain(rotated.certificatePem.trim().split("\n")[0]);

    const rows = await fixture.all<{ count: number; vendor_certificate_sha256: string }>(
      sql`SELECT COUNT(*) AS count, MIN(vendor_certificate_sha256) AS vendor_certificate_sha256 FROM services_apns_identity_request`,
    );
    expect(rows[0]?.count).toBe(1);
    expect(rows[0]?.vendor_certificate_sha256).not.toBe("");
  });

  it("rolls the rate-limit window over", async () => {
    await activeLicense();
    await approve();
    let current = now;
    const handler = handlerFor({
      apnsIdentity: {
        vendorCertificatePem: vendor.certificatePem,
        vendorPrivateKeyPem: vendor.privateKeyPem,
        rateLimit: 1,
        rateLimitWindowSeconds: 60,
        now: () => current,
        allowSelfSignedVendor: true,
      },
    });

    expect((await post(handler, "/v1/apns/identity/csr", await anotherCsr())).status).toBe(200);
    expect((await post(handler, "/v1/apns/identity/csr", await anotherCsr())).status).toBe(429);

    current = new Date(now.getTime() + 61_000);
    expect((await post(handler, "/v1/apns/identity/csr", await anotherCsr())).status).toBe(200);
  });

  it("is idempotent under concurrent requests", async () => {
    await activeLicense();
    await approve();
    const handler = handlerFor();

    const [left, right] = await Promise.all([
      post(handler, "/v1/apns/identity/csr", csrBody),
      post(handler, "/v1/apns/identity/csr", csrBody),
    ]);
    const [leftBody, rightBody] = (await Promise.all([
      left.json(),
      right.json(),
    ])) as Array<{ requestId: string; plist: string }>;

    expect(left.status).toBe(200);
    expect(right.status).toBe(200);
    expect(leftBody.requestId).toBe(rightBody.requestId);
    expect(leftBody.plist).toBe(rightBody.plist);

    const rows = await fixture.all<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_apns_identity_request`,
    );
    expect(rows[0]?.count).toBe(1);
  });
});
