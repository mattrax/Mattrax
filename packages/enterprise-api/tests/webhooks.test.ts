import { Effect, Layer } from "effect";
import type { CreateWebhookEndpointRequest } from "@mattrax/enterprise-domain";
import { FetchHttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import {
  EnterpriseBadRequest,
  EnterpriseNotFound,
  EnterprisePermissionDenied,
  EnterpriseUnauthorized,
} from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { WebhookAddressLookupError } from "@mattrax/mdm-core";
import type { WebhookAddressLookup } from "@mattrax/mdm-core";
import {
  makeDb,
  request,
  runEffect,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
  publicWebhookAddressLookup,
} from "./helpers.js";

const origin = "https://enterprise.test";

const authSecret = "enterprise-test-secret";

const now = new Date("2026-11-11T10:00:00.000Z");

const makeContext = (
  options: { role?: string; webhookAddressLookup?: WebhookAddressLookup } = {},
) => {
  const db = makeDb();
  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
  });
  db.store.organization.push(
    {
      id: "org-1",
      name: "Acme",
      slug: "acme",
      logo: null,
      displayName: null,
      supportEmail: null,
      brandColor: null,
      metadata: null,
      stripeCustomerId: null,
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "org-2",
      name: "Other",
      slug: "other",
      logo: null,
      displayName: null,
      supportEmail: null,
      brandColor: null,
      metadata: null,
      stripeCustomerId: null,
      createdAt: now,
      updatedAt: now,
    },
  );
  db.store.member.push(
    {
      id: "member-1",
      organizationId: "org-1",
      accountId: "user-1",
      role: options.role ?? "owner",
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "member-2",
      organizationId: "org-2",
      accountId: "user-1",
      role: "owner",
      createdAt: now,
      updatedAt: now,
    },
  );

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie
        ? Effect.succeed({ user: db.store.account[0], apiToken: undefined })
        : Effect.fail(new EnterpriseUnauthorized({ message: "Unauthenticated" }));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: this test never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods these tests exercise.
      auth: auth as any,
      authSecret,
      webhookAddressLookup: options.webhookAddressLookup ?? publicWebhookAddressLookup,
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

type Service = ReturnType<typeof createEnterpriseService>;

/** Route outbound webhooks through a fake fetch in the shared HTTP layer. */
const transportLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

const runWithFetch = <A, E>(effect: Effect.Effect<A, E, any>, fetchImpl: typeof globalThis.fetch) =>
  runEffect(effect.pipe(Effect.provide(transportLayer(fetchImpl))));

const create = (service: Service, payload: CreateWebhookEndpointRequest, tenantId = "org-1") =>
  runEffect(service.createWebhookEndpoint(request({ cookie: "1" }), tenantId, payload));

const list = (service: Service, tenantId = "org-1") =>
  runEffect(service.listWebhookEndpoints(request({ cookie: "1" }), tenantId));

describe("webhook endpoint CRUD", () => {
  it("creates an endpoint and returns the signing secret exactly once", async () => {
    const { db, service } = makeContext();

    const created = await create(service, {
      url: "https://hooks.example.com/mattrax",
      description: "SIEM",
      events: ["device.enrolled", "device.enrolled", "not.real" as never],
      enabled: true,
    });

    expect(created.secret).toMatch(/^whsec_/);
    expect(created.endpoint).toMatchObject({
      url: "https://hooks.example.com/mattrax",
      description: "SIEM",
      events: ["device.enrolled"],
      enabled: true,
      consecutiveFailures: 0,
      secretPrefix: created.secret.slice(-4),
    });
    expect("secret" in created.endpoint).toBe(false);

    const stored = db.store.webhook_endpoint[0]!;
    expect(stored.secret).not.toBe(created.secret);
    expect(String(stored.secret)).not.toContain(created.secret);

    const listed = await list(service);
    expect(listed.endpoints).toHaveLength(1);
    expect("secret" in listed.endpoints[0]).toBe(false);
    expect(db.store.audit_log.map((row) => row.action)).toContain("webhook.created");
  });

  it("rejects non-HTTPS, private and credential-bearing URLs", async () => {
    const { service } = makeContext();

    for (const url of [
      "http://hooks.example.com/mattrax",
      "https://127.0.0.1/mattrax",
      "https://localhost/mattrax",
      "https://user:pass@hooks.example.com/mattrax",
    ]) {
      await expect(create(service, { url, events: [] })).rejects.toBeInstanceOf(
        EnterpriseBadRequest,
      );
    }
  });

  it("rejects a hostname that resolves to a private address", async () => {
    const { service } = makeContext({
      webhookAddressLookup: () =>
        Effect.succeed([{ type: "A", value: "10.0.0.5", ttlSeconds: 60 }]),
    });

    await expect(
      create(service, { url: "https://hooks.example.com/mattrax", events: [] }),
    ).rejects.toMatchObject({
      message: "Webhook URLs must not target a private address",
    });
  });

  it("rejects a hostname with a mixed public and private answer", async () => {
    const { service } = makeContext({
      webhookAddressLookup: () =>
        Effect.succeed([
          { type: "A", value: "93.184.216.34", ttlSeconds: 60 },
          { type: "AAAA", value: "fd00::1", ttlSeconds: 60 },
        ]),
    });

    await expect(
      create(service, { url: "https://hooks.example.com/mattrax", events: [] }),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("rejects a hostname whose DNS lookup fails", async () => {
    const { service } = makeContext({
      webhookAddressLookup: () =>
        Effect.fail(new WebhookAddressLookupError({ message: "SERVFAIL" })),
    });

    await expect(
      create(service, { url: "https://hooks.example.com/mattrax", events: [] }),
    ).rejects.toMatchObject({ message: "Webhook URL hostname could not be resolved" });
  });

  it("rejects a patch that moves an endpoint to a private destination", async () => {
    let privateAnswers = false;
    const { db, service, headers } = makeContext({
      webhookAddressLookup: () =>
        Effect.succeed([
          {
            type: "A",
            value: privateAnswers ? "192.168.1.10" : "93.184.216.34",
            ttlSeconds: 0,
          },
        ]),
    });

    const created = await create(service, {
      url: "https://hooks.example.com/a",
      events: [],
    });
    privateAnswers = true;

    await expect(
      runEffect(
        service.patchWebhookEndpoint(request(headers), "org-1", created.endpoint.id, {
          url: "https://hooks.example.com/b",
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
    expect(db.store.webhook_endpoint[0]!.url).toBe("https://hooks.example.com/a");
  });

  it("re-checks the address before a test delivery", async () => {
    let privateAnswers = false;
    const { service, headers } = makeContext({
      webhookAddressLookup: () =>
        Effect.succeed([
          {
            type: "A",
            value: privateAnswers ? "127.0.0.1" : "93.184.216.34",
            ttlSeconds: 0,
          },
        ]),
    });
    const created = await create(service, {
      url: "https://hooks.example.com/a",
      events: [],
    });
    privateAnswers = true;
    let requests = 0;
    const fetch: typeof globalThis.fetch = async () => {
      requests += 1;

      return new Response("ok", { status: 200 });
    };

    const result = await runWithFetch(
      service.testWebhookEndpoint(request(headers), "org-1", created.endpoint.id),
      fetch,
    );

    expect(requests).toBe(0);
    expect(result).toMatchObject({
      status: "failed",
      error: "Webhook URLs must not target a private address",
    });
  });

  it("updates, rotates and deletes an endpoint", async () => {
    const { db, service, headers } = makeContext();

    const created = await create(service, {
      url: "https://hooks.example.com/a",
      events: ["device.enrolled"],
    });

    const patched = await runEffect(
      service.patchWebhookEndpoint(request(headers), "org-1", created.endpoint.id, {
        url: "https://hooks.example.com/b",
        events: ["device.unenrolled"],
        enabled: false,
      }),
    );

    expect(patched).toMatchObject({
      url: "https://hooks.example.com/b",
      events: ["device.unenrolled"],
      enabled: false,
    });

    const rotated = await runEffect(
      service.rotateWebhookSecret(request(headers), "org-1", created.endpoint.id),
    );

    expect(rotated.secret).toMatch(/^whsec_/);
    expect(rotated.secret).not.toBe(created.secret);
    expect(db.store.webhook_endpoint[0]!.secretPrefix).toBe(rotated.secret.slice(-4));

    await runEffect(service.deleteWebhookEndpoint(request(headers), "org-1", created.endpoint.id));
    expect(db.store.webhook_endpoint).toHaveLength(0);
    expect(db.store.audit_log.map((row) => row.action)).toEqual(
      expect.arrayContaining(["webhook.updated", "webhook.secret_rotated", "webhook.deleted"]),
    );
  });

  it("is tenant-scoped for every operation", async () => {
    const { service, headers } = makeContext();

    const created = await create(service, {
      url: "https://hooks.example.com/a",
      events: [],
    });

    // The same user owns org-2, but must not see or mutate org-1's endpoint.
    expect((await list(service, "org-2")).endpoints).toHaveLength(0);
    await expect(
      runEffect(
        service.patchWebhookEndpoint(request(headers), "org-2", created.endpoint.id, {
          enabled: false,
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
    await expect(
      runEffect(service.deleteWebhookEndpoint(request(headers), "org-2", created.endpoint.id)),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
    await expect(
      runEffect(service.rotateWebhookSecret(request(headers), "org-2", created.endpoint.id)),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
    expect((await list(service, "org-2")).endpoints).toHaveLength(0);
  });

  it("limits the whole surface to owners and admins", async () => {
    const { service, headers } = makeContext({ role: "member" });
    await expect(list(service)).rejects.toBeInstanceOf(EnterprisePermissionDenied);
    await expect(
      create(service, { url: "https://hooks.example.com/a", events: [] }),
    ).rejects.toBeInstanceOf(EnterprisePermissionDenied);

    const auditor = makeContext({ role: "auditor" });
    await expect(list(auditor.service)).rejects.toBeInstanceOf(EnterprisePermissionDenied);

    const admin = makeContext({ role: "admin" });
    await expect(list(admin.service)).resolves.toMatchObject({ endpoints: [] });
    expect(headers.cookie).toBeDefined();
  });
});

describe("webhook test delivery", () => {
  it("sends a test event and records the outcome", async () => {
    const calls: Array<string> = [];
    const fetch: typeof globalThis.fetch = async (input) => {
      calls.push(String(input));

      return new Response("ok", { status: 200 });
    };
    const { db, service, headers } = makeContext();

    const created = await create(service, {
      url: "https://hooks.example.com/a",
      events: ["device.enrolled"],
    });

    const result = await runWithFetch(
      service.testWebhookEndpoint(request(headers), "org-1", created.endpoint.id),
      fetch,
    );

    expect(result.status).toBe("succeeded");
    expect(result.responseStatus).toBe(200);
    expect(calls).toEqual(["https://hooks.example.com/a"]);
    expect(db.store.webhook_delivery[0]).toMatchObject({
      event: "webhook.test",
      status: "succeeded",
      attempt: 1,
      responseStatus: 200,
    });
    expect(db.store.webhook_endpoint[0]).toMatchObject({
      lastDeliveryStatus: "succeeded",
      consecutiveFailures: 0,
    });
  });

  it("reports a failing endpoint without throwing", async () => {
    const fetch: typeof globalThis.fetch = async () => new Response("nope", { status: 500 });
    const { db, service, headers } = makeContext();

    const created = await create(service, {
      url: "https://hooks.example.com/a",
      events: [],
    });

    const result = await runWithFetch(
      service.testWebhookEndpoint(request(headers), "org-1", created.endpoint.id),
      fetch,
    );

    expect(result).toMatchObject({
      status: "failed",
      responseStatus: 500,
      error: "Endpoint responded with HTTP 500",
    });
    expect(db.store.webhook_endpoint[0]).toMatchObject({
      lastDeliveryStatus: "failed",
      consecutiveFailures: 1,
    });
  });
});

describe("webhook event emission", () => {
  it("emits device.unenrolled when an administrator deletes a device", async () => {
    const calls: Array<string> = [];
    const fetch: typeof globalThis.fetch = async (input) => {
      calls.push(String(input));

      return new Response("ok", { status: 200 });
    };
    const { db, service, headers } = makeContext();
    db.store.device.push({
      id: "device-1",
      organizationId: "org-1",
      proto: "apple",
      status: "enrolled",
      name: "Mac",
      serial: "SERIAL-1",
      enrolledAt: now,
      lastSeenAt: now,
    });
    await create(service, {
      url: "https://hooks.example.com/a",
      events: ["device.unenrolled"],
    });

    await runWithFetch(service.deleteDevices(request(headers), "org-1", ["device-1"]), fetch);
    expect(db.store.device).toHaveLength(0);
    expect(calls).toEqual(["https://hooks.example.com/a"]);
    expect(db.store.webhook_delivery[0]).toMatchObject({
      event: "device.unenrolled",
      status: "succeeded",
    });
  });

  it("emits enrollment.attempt_failed for a bad enrollment password", async () => {
    const calls: Array<string> = [];
    const fetch: typeof globalThis.fetch = async (input) => {
      calls.push(String(input));

      return new Response("ok", { status: 200 });
    };
    const { db, service } = makeContext();
    db.store.enterprise_enrollment.push({
      id: "enr-1",
      organizationId: "org-1",
      code: "right-code",
      enrollmentAccess: "open",
      enabledApple: true,
      enabledWindows: true,
      enabledAndroid: false,
      enabledAssetTag: false,
      maxDevices: 100,
      createdAt: now,
      updatedAt: now,
    });
    await create(service, { url: "https://hooks.example.com/a", events: [] });

    const result = await runWithFetch(
      service.getEnrollment("enr-1", "wrong-code", { platform: "apple", ip: "203.0.113.9" }),
      fetch,
    );

    expect(result.authenticated).toBe(false);
    expect(calls).toEqual(["https://hooks.example.com/a"]);
    expect(db.store.webhook_delivery[0]).toMatchObject({
      event: "enrollment.attempt_failed",
      status: "succeeded",
    });
    expect(JSON.stringify(db.store.webhook_delivery[0]!.payload)).toContain("bad_code");
  });
});
