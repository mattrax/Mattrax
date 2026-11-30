import { createHash } from "node:crypto";
import { Effect, Layer } from "effect";
import { sql } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  deploymentRequestHeaders,
  exportDeploymentPrivateKey,
  exportDeploymentPublicKey,
  generateDeploymentKeyPair,
  deploymentKeyFingerprint,
  deploymentIdFromFingerprint,
  signDeploymentRequest,
} from "@mattrax/crypto";
import {
  makeRemoteBillingService,
  revokeDeploymentIdentity,
  ServicesDbService,
} from "@mattrax/enterprise-billing";
import type { DeploymentRequestSigner, ServicesDb } from "@mattrax/enterprise-billing";
import { makeServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import type { ServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import { createServicesHandler } from "./app.ts";

const licenseKey = "mtx_lic_deployment_identity_test";
const licenseId = "lic-deployment-identity";
const origin = "https://mdm.identity.test";
const now = new Date("2026-12-01T10:00:00.000Z");

const sha256 = (value: string) => createHash("sha256").update(value).digest("hex");

type Key = {
  publicKey: string;
  privateKey: string;
  fingerprint: string;
};

const keyPair = async (): Promise<Key> => {
  const pair = await generateDeploymentKeyPair();
  const publicKey = await exportDeploymentPublicKey(pair.publicKey);
  const privateKey = await exportDeploymentPrivateKey(pair.privateKey);

  return {
    publicKey,
    privateKey,
    fingerprint: await deploymentKeyFingerprint(publicKey),
  };
};

const signed = async (
  path: string,
  body: string,
  key: Key,
  timestamp = Math.floor(Date.now() / 1_000).toString(),
) => ({
  ...deploymentRequestHeaders(
    key.fingerprint,
    timestamp,
    await signDeploymentRequest(key.privateKey, { method: "POST", path, timestamp, body }),
  ),
  "content-type": "application/json",
  authorization: `Bearer ${licenseKey}`,
});

/** The shape runtime code derives from its sealed identity. */
const signerFor = (key: Key): DeploymentRequestSigner => ({
  fingerprint: key.fingerprint,
  publicKey: key.publicKey,
  algorithm: "Ed25519",
  signRequest: (input) =>
    Effect.promise(async () => {
      const timestamp = input.timestamp ?? Math.floor(Date.now() / 1_000).toString();

      return {
        timestamp,
        signature: await signDeploymentRequest(key.privateKey, {
          method: input.method,
          path: input.path,
          timestamp,
          body: input.body,
        }),
      };
    }),
});

describe("deployment identity registration and signed requests", () => {
  let fixture: ServicesTestDatabase;
  let db: ServicesDb;
  let handler: (request: Request) => Promise<Response>;

  beforeEach(async () => {
    fixture = await makeServicesTestDatabase();
    db = fixture.db;
    handler = createServicesHandler({
      dbLayer: Layer.succeed(ServicesDbService, db),
      postHogProxy: { enabled: false },
    }).handler;

    await fixture.run(
      sql`INSERT INTO services_deployment_license
        (id, name, license_key_hash, license_key_prefix, origin, plan, device_count, tenant_count,
         cancel_at_period_end, created_at, updated_at)
        VALUES (${licenseId}, 'Identity Test', ${sha256(licenseKey)}, 'mtx_lic_',
          NULL, 'device', 0, 0, 0, ${now.getTime()}, ${now.getTime()})`,
    );
  });

  afterEach(async () => {
    await fixture.dispose();
  });

  const post = (path: string, body: string, headers: Record<string, string>) =>
    handler(
      new Request(`https://services.test${path}`, {
        method: "POST",
        headers,
        body,
      }),
    );

  it("keeps the bearer-only path for installations without a key", async () => {
    const body = JSON.stringify({ origin, deviceCount: 3, tenantCount: 1 });

    const response = await post("/api/platform/billing/usage", body, {
      "content-type": "application/json",
      authorization: `Bearer ${licenseKey}`,
    });

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ status: "ok" });
  });

  it("registers the key on the first usage call and verifies later signatures", async () => {
    const key = await keyPair();
    const firstBody = JSON.stringify({
      origin,
      deviceCount: 2,
      tenantCount: 1,
      identity: { publicKey: key.publicKey, fingerprint: key.fingerprint },
    });

    const first = await post("/api/platform/billing/usage", firstBody, {
      "content-type": "application/json",
      authorization: `Bearer ${licenseKey}`,
    });

    expect(first.status).toBe(200);

    const registered = await fixture.get<{ public_key: string; revoked_at: number | null }>(
      sql`SELECT public_key, revoked_at FROM services_deployment_identity WHERE license_id = ${licenseId}`,
    );
    expect(registered).toEqual({ public_key: key.publicKey, revoked_at: null });

    const body = JSON.stringify({ origin, deviceCount: 2, tenantCount: 1 });
    const response = await post(
      "/api/platform/billing/usage",
      body,
      await signed("/api/platform/billing/usage", body, key),
    );

    expect(response.status).toBe(200);
  });

  it("rejects a tampered signed body instead of falling back to the bearer", async () => {
    const key = await keyPair();
    const body = JSON.stringify({ origin, deviceCount: 2, tenantCount: 1 });
    const headers = await signed("/api/platform/billing/usage", body, key);

    const tampered = body.replace('"deviceCount":2', '"deviceCount":99');
    const response = await post("/api/platform/billing/usage", tampered, headers);

    expect(response.status).toBe(401);
    await expect(response.json()).resolves.toEqual({
      message: "Invalid deployment signature.",
    });
  });

  it("rotates with an overlap and rejects a revoked key", async () => {
    const first = await keyPair();
    const second = await keyPair();

    const register = async (key: Key, previousFingerprint?: string) => {
      const body = JSON.stringify({
        origin,
        identity: { publicKey: key.publicKey, fingerprint: key.fingerprint },
        ...(previousFingerprint ? { previousFingerprint } : {}),
      });

      return post("/v1/deployment/identity", body, {
        "content-type": "application/json",
        authorization: `Bearer ${licenseKey}`,
      });
    };

    expect((await register(first)).status).toBe(200);
    const rotated = await register(second, first.fingerprint);
    expect(rotated.status).toBe(200);

    const rows = await fixture.all<{
      fingerprint: string;
      rotated_at: number | null;
      revoked_at: number | null;
    }>(
      sql`SELECT fingerprint, rotated_at, revoked_at FROM services_deployment_identity
        WHERE license_id = ${licenseId} ORDER BY created_at ASC`,
    );

    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatchObject({ fingerprint: first.fingerprint, revoked_at: null });
    expect(rows[0]?.rotated_at).not.toBeNull();
    expect(rows[1]).toMatchObject({ fingerprint: second.fingerprint, revoked_at: null });

    // The old key still works during the overlap.
    const body = JSON.stringify({ origin, deviceCount: 2, tenantCount: 1 });
    expect(
      (
        await post(
          "/api/platform/billing/usage",
          body,
          await signed("/api/platform/billing/usage", body, first),
        )
      ).status,
    ).toBe(200);

    await Effect.runPromise(
      revokeDeploymentIdentity(db, { licenseId, fingerprint: first.fingerprint }),
    );

    const rejected = await post(
      "/api/platform/billing/usage",
      body,
      await signed("/api/platform/billing/usage", body, first),
    );

    expect(rejected.status).toBe(401);
  });

  it("signs heartbeats and returns the stable deployment id", async () => {
    const key = await keyPair();
    const registration = JSON.stringify({
      origin,
      identity: { publicKey: key.publicKey, fingerprint: key.fingerprint },
    });

    const registered = await post("/v1/deployment/identity", registration, {
      "content-type": "application/json",
      authorization: `Bearer ${licenseKey}`,
    });
    expect(registered.status).toBe(200);

    const body = JSON.stringify({ origin, version: "1.2.3" });
    const response = await post(
      "/v1/deployment/heartbeat",
      body,
      await signed("/v1/deployment/heartbeat", body, key),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({
      status: "ok",
      deploymentId: deploymentIdFromFingerprint(key.fingerprint),
      signed: true,
    });
  });

  it("rejects stale timestamps and incomplete signature headers", async () => {
    const key = await keyPair();
    const registration = JSON.stringify({
      origin,
      identity: { publicKey: key.publicKey, fingerprint: key.fingerprint },
    });

    expect(
      (
        await post("/v1/deployment/identity", registration, {
          "content-type": "application/json",
          authorization: `Bearer ${licenseKey}`,
        })
      ).status,
    ).toBe(200);

    const body = JSON.stringify({ origin, deviceCount: 2, tenantCount: 1 });

    const stale = await post(
      "/api/platform/billing/usage",
      body,
      await signed("/api/platform/billing/usage", body, key, "1000000000"),
    );
    expect(stale.status).toBe(401);

    const incomplete = await post("/api/platform/billing/usage", body, {
      "content-type": "application/json",
      authorization: `Bearer ${licenseKey}`,
      "x-mattrax-deployment-fingerprint": key.fingerprint,
    });
    expect(incomplete.status).toBe(401);

    const emptySignature = await post("/api/platform/billing/usage", body, {
      "content-type": "application/json",
      authorization: `Bearer ${licenseKey}`,
      "x-mattrax-deployment-fingerprint": key.fingerprint,
      "x-mattrax-deployment-timestamp": Math.floor(Date.now() / 1_000).toString(),
      "x-mattrax-deployment-signature": "",
    });
    expect(emptySignature.status).toBe(401);
  });

  it("signs the real billing transport and services verifies it end to end", async () => {
    const key = await keyPair();
    const billing = makeRemoteBillingService({
      url: "https://services.test",
      licenseKey,
      origin,
      identity: signerFor(key),
      fetch: async (input, init) => handler(new Request(input, init)),
    });

    await Effect.runPromise(billing.reportUsage({ deviceCount: 2, tenantCount: 1 }));

    const [license] = await fixture.all<{ device_count: number }>(
      sql`SELECT device_count FROM services_deployment_license WHERE id = ${licenseId}`,
    );
    const [identity] = await fixture.all<{ public_key: string; revoked_at: number | null }>(
      sql`SELECT public_key, revoked_at FROM services_deployment_identity WHERE license_id = ${licenseId}`,
    );

    expect(license?.device_count).toBe(2);
    expect(identity).toEqual({ public_key: key.publicKey, revoked_at: null });
  });

  it("does not store or return private key material", async () => {
    const key = await keyPair();
    const body = JSON.stringify({
      origin,
      identity: { publicKey: key.publicKey, fingerprint: key.fingerprint },
    });

    const response = await post("/v1/deployment/identity", body, {
      "content-type": "application/json",
      authorization: `Bearer ${licenseKey}`,
    });
    const text = await response.text();

    expect(text).not.toContain(key.privateKey);
    expect(text).not.toMatch(/private/i);

    const [row] = await fixture.all<Record<string, string | number | null>>(
      sql`SELECT * FROM services_deployment_identity WHERE license_id = ${licenseId}`,
    );
    const serialised = JSON.stringify(row);

    expect(serialised).not.toContain(key.privateKey);
    expect(serialised).not.toMatch(/private/i);

    const [license] = await fixture.all<{ device_count: number }>(
      sql`SELECT device_count FROM services_deployment_license WHERE id = ${licenseId}`,
    );
    expect(license?.device_count).toBe(0);
  });
});
