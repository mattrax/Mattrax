import { Effect, Schema } from "effect";
import { describe, expect, it } from "vitest";
import { R2 } from "@mattrax/enterprise-core";
import { StorageUsageCache } from "@mattrax/enterprise-backend";
import type { R2Bucket } from "@mattrax/enterprise-core";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { makeDb, request, runEffect, schema, makeTestEnterpriseConfig } from "./helpers.js";

const origin = "https://enterprise.test";
const authSecret = "r2-injection-test-secret";
const headers = { cookie: "mattrax_session=test" };

/**
 * Every operation deliberately records its arguments. A handler that silently
 * used a private bucket adapter instead of the injected service would leave
 * these arrays empty while the test still saw a successful response.
 */
const makeTrackingBucket = () => {
  const objects = new Map<string, string>();
  const puts: string[] = [];
  const gets: string[] = [];
  const deletes: string[] = [];
  const lists: string[] = [];

  const object = (key: string, value: string) => ({
    key,
    version: "1",
    size: new TextEncoder().encode(value).byteLength,
    etag: "etag",
    httpEtag: "etag",
    uploaded: new Date(),
    body: new ReadableStream(),
    bodyUsed: false,
    text: async () => value,
    arrayBuffer: async () => new TextEncoder().encode(value).buffer,
    json: async () => JSON.parse(value),
    blob: async () => new Blob([value]),
  });

  const bucket: R2Bucket = {
    head: async (key) => {
      const value = objects.get(key);

      return value === undefined ? null : object(key, value);
    },
    get: async (key) => {
      gets.push(key);

      const value = objects.get(key);

      return value === undefined ? null : object(key, value);
    },
    put: async (key, value) => {
      const text =
        typeof value === "string"
          ? value
          : value instanceof Uint8Array
            ? new TextDecoder().decode(value)
            : String(value);

      puts.push(key);
      objects.set(key, text);

      return object(key, text);
    },
    delete: async (keys) => {
      for (const key of Schema.is(Schema.String)(keys) ? [keys] : keys) {
        deletes.push(key);
        objects.delete(key);
      }
    },
    list: async (options) => {
      lists.push(options?.prefix ?? "");

      return {
        objects: [...objects.entries()].flatMap(([key, value]) =>
          !options?.prefix || key.startsWith(options.prefix)
            ? [{ ...object(key, value), body: undefined }]
            : [],
        ),
        truncated: false,
        delimitedPrefixes: [],
      };
    },
  };

  return { bucket, objects, puts, gets, deletes, lists };
};

const makeContext = (
  options: {
    db?: ReturnType<typeof makeDb>;
    storage?: ReturnType<typeof makeTrackingBucket>;
    usageCache?: StorageUsageCache;
  } = {},
) => {
  const db = options.db ?? makeDb();
  const storage = options.storage ?? makeTrackingBucket();
  const at = new Date();

  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: at,
    updatedAt: at,
  });

  const auth = {
    requireUser: (input: any) => {
      const inputHeaders =
        input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return inputHeaders.cookie
        ? Effect.succeed({ user: db.store.account[0] })
        : Effect.fail(new Error("unauthenticated"));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      r2: R2.make(storage.bucket),
      usageCache: options.usageCache,
      // SAFETY: the fake implements only the auth methods these tests exercise.
      auth: auth as any,
      authSecret,
    }),
  );

  return { db, service, storage };
};

const createTenant = async (context: ReturnType<typeof makeContext>) =>
  runEffect(context.service.createTenant(request(headers), { name: "Acme", slug: "acme" }));

describe("injected R2 service", () => {
  it("is used by backups and backup deletion", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);

    const run = await runEffect(context.service.runTenantBackup(request(headers), tenant.id));

    // A chunked backup writes one part per page plus its manifest.
    expect(context.storage.puts.length).toBeGreaterThan(1);
    expect(context.storage.puts).toContain(run.r2Key!);
    expect(context.storage.objects.has(run.r2Key!)).toBe(true);

    await runEffect(context.service.deleteTenantBackup(request(headers), tenant.id, run.id));

    expect(context.storage.deletes).toContain(run.r2Key!);
    expect(context.storage.objects.has(run.r2Key!)).toBe(false);
  });

  it("is used by tenant storage usage and teardown", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const run = await runEffect(context.service.runTenantBackup(request(headers), tenant.id));

    const usage = await runEffect(context.service.storageUsage(request(headers), tenant.id, {}));

    expect(context.storage.lists.length).toBeGreaterThan(0);
    expect(usage.objectCount).toBeGreaterThan(1);
    expect(usage.usedBytes).toBeGreaterThan(0);

    // Reopening storage settings serves the recent scan instead of listing the
    // whole tenant prefix again; the response still names the scan time.
    const listCalls = context.storage.lists.length;
    const cached = await runEffect(context.service.storageUsage(request(headers), tenant.id, {}));

    expect(context.storage.lists).toHaveLength(listCalls);
    expect(cached.computedAt).toBe(usage.computedAt);

    const deletesBefore = context.storage.deletes.length;

    await runEffect(context.service.deleteTenant(request(headers), tenant.id));

    expect(context.storage.lists.length).toBeGreaterThan(1);
    expect(context.storage.deletes.length).toBeGreaterThan(deletesBefore);
    expect(context.storage.objects.has(run.r2Key!)).toBe(false);
  });

  it("shares an injected scan cache across service instances and refreshes past it", async () => {
    const cache = new StorageUsageCache();
    const first = makeContext({ usageCache: cache });
    const tenant = await createTenant(first);

    await runEffect(first.service.runTenantBackup(request(headers), tenant.id));

    const usage = await runEffect(first.service.storageUsage(request(headers), tenant.id, {}));
    const listCalls = first.storage.lists.length;

    // A Worker builds a new service graph per request. The module-level cache
    // supplied by the host must still serve the previous scan.
    const second = makeContext({
      db: first.db,
      storage: first.storage,
      usageCache: cache,
    });
    const cached = await runEffect(second.service.storageUsage(request(headers), tenant.id, {}));

    expect(second.storage.lists).toHaveLength(listCalls);
    expect(cached.computedAt).toBe(usage.computedAt);

    const refreshed = await runEffect(
      second.service.storageUsage(request(headers), tenant.id, { refresh: true }),
    );

    expect(second.storage.lists.length).toBeGreaterThan(listCalls);
    expect(refreshed.objectCount).toBe(usage.objectCount);
  });

  it("is used by policy application upload and download", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const policy = await runEffect(
      context.service.createPolicy(request(headers), tenant.id, { name: "Baseline" }),
    );

    const uploaded = await runEffect(
      context.service.uploadPolicyApplication(request(headers), tenant.id, policy.id, {
        fileName: "payload.pkg",
        contentType: "application/octet-stream",
        content: btoa("policy-package"),
      }),
    );

    expect(context.storage.puts).toHaveLength(1);
    expect(context.storage.puts[0]).toContain(tenant.id);
    expect(context.storage.puts[0]).toContain(uploaded.sha256);

    const downloaded = await runEffect(
      context.service.downloadPolicyApplication(
        request(headers),
        tenant.id,
        policy.id,
        uploaded.sha256,
      ),
    );

    expect(context.storage.gets).toHaveLength(1);
    expect(downloaded.content).toBe(btoa("policy-package"));
  });

  it("is used by handover archive export and download", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const at = new Date();

    context.db.store.device.push({
      id: "device-1",
      organizationId: tenant.id,
      proto: "apple",
      status: "enrolled",
      name: "MacBook",
      serial: "SERIAL-1",
      assetTag: "AST-1",
      notes: "handover",
      model: "MacBookPro18,3",
      dmIdentifier: "udid-1",
      enrolledAt: at,
      lastSeenAt: at,
    });

    const created = await runEffect(
      context.service.createDeviceHandover(request(headers), tenant.id, {
        ids: ["device-1"],
        passphrase: "correct horse battery staple",
        reason: "Returning the laptop to its owner",
      }),
    );

    expect(context.storage.puts).toHaveLength(1);
    expect(context.storage.puts[0]).toContain("handovers/");

    const downloaded = await runEffect(
      context.service.downloadDeviceHandover(request(headers), tenant.id, created.id, {
        token: created.downloadToken,
      }),
    );

    expect(context.storage.gets).toEqual([context.storage.puts[0]]);
    expect(downloaded.filename).toBe(created.filename);
  });
});
