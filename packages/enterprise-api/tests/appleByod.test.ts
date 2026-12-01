import { Effect, Layer } from "effect";
import { FetchHttpClient, HttpRouter, HttpServer, HttpServerResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { installGlobal } from "../../config/testing/globals.ts";
import { recorder } from "../../config/testing/recorder.ts";
import { Db } from "@mattrax/enterprise-core";
import {
  EnterpriseBadRequest,
  EnterpriseConflict,
  EnterpriseForbidden,
  EnterpriseInternal,
  EnterpriseNotConfigured,
  EnterpriseNotFound,
  EnterpriseService as EnterpriseServiceTag,
} from "@mattrax/enterprise-domain";
import {
  appleByodBlockers,
  appleByodChallengeProblem,
  appleByodDiscoveryResponse,
  appleByodDiscoveryDocument,
  appleByodDocumentJson,
  appleByodRoutes,
  appleByodTokenProblem,
  APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES,
  AppleByodDiscoveryError,
  createEnterpriseService,
  fetchAppleByodDiscoveryHop,
  normalizeAppleByodDomain,
  probeAppleByodDiscovery,
} from "@mattrax/enterprise-api";
import {
  makeDb,
  request,
  runEffect,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
} from "./helpers.js";

const origin = "https://app.test";

const now = new Date("2026-11-24T10:00:00.000Z");

const makeService = (initial: Parameters<typeof makeDb>[0] = {}) => {
  const db = makeDb(initial);
  const user = {
    id: "account-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    disabled: false,
    authRevision: "revision-1",
    defaultTenantId: null,
    createdAt: now,
    updatedAt: now,
  };
  // SAFETY: the discovery/patch paths under test only need these two auth
  // members; no dashboard session is created by this suite.
  const auth = {
    requireUser: () => Effect.succeed({ user }),
    requireStepUp: () => Effect.void,
  } as never;
  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      r2: makeTestR2(),
      auth,
      authSecret: "test-secret",
    }),
  );

  return { db, service, auth };
};

const organization = (id: string) => ({
  id,
  name: id,
  slug: id,
  createdAt: now,
  updatedAt: now,
});

const byodConfig = (
  overrides: Record<string, string | number | boolean | Date | null | undefined> = {},
) => ({
  organizationId: "org-1",
  enabled: true,
  domain: "school.example",
  validatedAt: now,
  hardwareValidationRequired: false,
  hardwareValidatedAt: now,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

describe("Apple BYOD discovery document", () => {
  it("has the exact shape and BaseURL Apple requires", () => {
    const document = appleByodDiscoveryDocument({
      organizationId: "org-1",
      domain: "school.example",
    });

    expect(document).toEqual({
      Servers: [
        {
          Version: "mdm-byod",
          BaseURL: "https://school.example/mdm/apple/byod/org-1/enroll",
        },
      ],
    });

    expect(
      JSON.parse(appleByodDocumentJson({ organizationId: "org-1", domain: "school.example" })),
    ).toEqual(document);
  });

  it("normalises domains and rejects schemes, paths and single labels", () => {
    expect(normalizeAppleByodDomain(" School.Example. ")).toBe("school.example");
    expect(normalizeAppleByodDomain("https://school.example")).toBeNull();
    expect(normalizeAppleByodDomain("school.example/path")).toBeNull();
    expect(normalizeAppleByodDomain("localhost")).toBeNull();
  });
});

describe("Apple BYOD token policy", () => {
  const base = {
    organizationId: "org-1",
    storedOrganizationId: "org-1",
    requestHash: "request",
    storedRequestHash: "request",
    managedAppleAccount: "student@school.example",
    tokenExpiresAt: new Date(now.getTime() + 60_000),
    tokenConsumedAt: null,
    now,
  };

  it("accepts a live token bound to the tenant and request", () => {
    expect(appleByodTokenProblem(base)).toBeNull();
  });

  it("rejects tenant, request, account, expiry and replay mismatches", () => {
    expect(appleByodTokenProblem({ ...base, storedOrganizationId: "org-2" })).toBe(
      "tenant_mismatch",
    );
    expect(appleByodTokenProblem({ ...base, storedRequestHash: "other" })).toBe("request_mismatch");
    expect(appleByodTokenProblem({ ...base, managedAppleAccount: null })).toBe("account_missing");
    expect(appleByodTokenProblem({ ...base, tokenExpiresAt: new Date(now.getTime() - 1) })).toBe(
      "expired",
    );
    expect(appleByodTokenProblem({ ...base, tokenConsumedAt: now })).toBe("used");
  });

  it("refuses an expired or already-authorised device challenge", () => {
    expect(
      appleByodChallengeProblem({
        challengeExpiresAt: new Date(now.getTime() + 60_000),
        authorizedAt: null,
        tokenHash: null,
        now,
      }),
    ).toBeNull();
    expect(
      appleByodChallengeProblem({
        challengeExpiresAt: new Date(now.getTime() - 1),
        authorizedAt: null,
        tokenHash: null,
        now,
      }),
    ).toBe("expired");
    expect(
      appleByodChallengeProblem({
        challengeExpiresAt: new Date(now.getTime() + 60_000),
        authorizedAt: now,
        tokenHash: null,
        now,
      }),
    ).toBe("used");
  });
});

describe("Apple BYOD discovery host resolution", () => {
  it("answers the tenant configured for the exact host", async () => {
    const { service } = makeService({
      organization: [organization("org-1")],
      sso_domain: [{ domain: "school.example", organizationId: "org-1", isVerified: true }],
      apple_byod_config: [byodConfig()],
    });

    const result = await runEffect(service.appleByodDiscovery("school.example"));

    expect(result.status).toBe(200);
    expect(result.body).toEqual({
      Servers: [
        {
          Version: "mdm-byod",
          BaseURL: "https://school.example/mdm/apple/byod/org-1/enroll",
        },
      ],
    });
  });

  it("does not serve another tenant's document for a shared deployment host", async () => {
    const { service } = makeService({
      organization: [organization("org-1"), organization("org-2")],
      apple_byod_config: [
        byodConfig(),
        byodConfig({ organizationId: "org-2", domain: "other.example" }),
      ],
    });

    expect((await runEffect(service.appleByodDiscovery("other.example"))).status).toBe(200);
    expect((await runEffect(service.appleByodDiscovery("app.test"))).status).toBe(404);
  });

  it("explains that a verified domain has no BYOD configuration", async () => {
    const { service } = makeService({
      organization: [organization("org-1")],
      sso_domain: [{ domain: "school.example", organizationId: "org-1", isVerified: true }],
    });

    const result = await runEffect(service.appleByodDiscovery("school.example"));

    expect(result.status).toBe(404);
    expect(JSON.stringify(result.body)).toContain("not configured");
  });

  it("withholds the document when disabled or awaiting real-device validation", async () => {
    const disabled = makeService({
      organization: [organization("org-1")],
      apple_byod_config: [byodConfig({ enabled: false })],
    });
    const unvalidated = makeService({
      organization: [organization("org-1")],
      apple_byod_config: [
        byodConfig({ hardwareValidationRequired: true, hardwareValidatedAt: null }),
      ],
    });

    expect((await runEffect(disabled.service.appleByodDiscovery("school.example"))).status).toBe(
      403,
    );
    expect((await runEffect(unvalidated.service.appleByodDiscovery("school.example"))).status).toBe(
      403,
    );
  });
});

describe("Apple BYOD setup blockers", () => {
  it("requires a domain, SSO and APNs", () => {
    expect(
      appleByodBlockers({
        domain: null,
        domains: [],
        ssoEnabled: false,
        apnsConfigured: false,
      }),
    ).toHaveLength(3);
  });

  it("rejects a domain that is not verified for the tenant", () => {
    expect(
      appleByodBlockers({
        domain: "unverified.example",
        domains: [{ domain: "school.example" }],
        ssoEnabled: true,
        apnsConfigured: true,
      }),
    ).toEqual([
      "unverified.example is not a verified domain for this tenant. Refresh Entra domains.",
    ]);
  });

  it("blocks a tenant-hosted domain on Mattrax Cloud", () => {
    expect(
      appleByodBlockers({
        domain: "school.example",
        domains: [{ domain: "school.example" }],
        ssoEnabled: true,
        apnsConfigured: true,
        hosted: true,
        deploymentHost: "e.mattrax.app",
      }),
    ).toHaveLength(1);
  });

  it("refuses to enable without a domain or with an unverified domain", async () => {
    const { service } = makeService({
      account: [
        {
          id: "account-1",
          name: "Owner",
          email: "owner@example.com",
          emailVerified: true,
          disabled: false,
          authRevision: "revision-1",
          createdAt: now,
          updatedAt: now,
        },
      ],
      organization: [organization("org-1")],
      member: [
        {
          id: "member-1",
          organizationId: "org-1",
          accountId: "account-1",
          role: "owner",
          customRoleId: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      sso_config: [
        {
          organizationId: "org-1",
          enabled: true,
          azureTenantId: "entra-tenant",
          autoProvision: true,
          requireMfa: false,
          createdAt: now,
          updatedAt: now,
        },
      ],
      apple_push_certificate: [
        {
          organizationId: "org-1",
          topic: "com.apple.mgmt.External.org-1",
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    await expect(
      runEffect(service.patchAppleByodConfig(request(), "org-1", { enabled: true })),
    ).rejects.toThrow(/verified domain/i);

    await expect(
      runEffect(
        service.patchAppleByodConfig(request(), "org-1", {
          enabled: true,
          domain: "unverified.example",
        }),
      ),
    ).rejects.toThrow(/not a verified domain/i);

    const info = await runEffect(service.getAppleByodConfig(request(), "org-1"));

    expect(info.domains).toEqual([]);
    expect(info.blockers.length).toBeGreaterThan(0);
  });

  it("tests the selected domain before it is saved", async () => {
    const saved = new Date("2026-11-20T10:00:00.000Z");
    const { service, db } = makeService({
      account: [
        {
          id: "account-1",
          name: "Owner",
          email: "owner@example.com",
          emailVerified: true,
          disabled: false,
          authRevision: "revision-1",
          createdAt: now,
          updatedAt: now,
        },
      ],
      organization: [organization("org-1")],
      member: [
        {
          id: "member-1",
          organizationId: "org-1",
          accountId: "account-1",
          role: "owner",
          customRoleId: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      sso_config: [
        {
          organizationId: "org-1",
          enabled: true,
          azureTenantId: "entra-tenant",
          autoProvision: true,
          requireMfa: false,
          createdAt: now,
          updatedAt: now,
        },
      ],
      apple_push_certificate: [
        {
          organizationId: "org-1",
          topic: "com.apple.mgmt.External.org-1",
          createdAt: now,
          updatedAt: now,
        },
      ],
      sso_domain: [
        { domain: "a.example", organizationId: "org-1", isVerified: true },
        { domain: "b.example", organizationId: "org-1", isVerified: true },
      ],
      apple_byod_config: [byodConfig({ domain: "a.example", validatedAt: saved })],
    });
    let requested = "";

    const restoreFetch = installGlobal(
      "fetch",
      recorder(async (url: URL) => {
        requested = url.toString();

        return new Response(
          appleByodDocumentJson({ organizationId: "org-1", domain: "b.example" }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }),
    );

    try {
      const result = await runEffect(
        service.testAppleByodConfig(request(), "org-1", { domain: "b.example" }),
      );

      expect(result.ok).toBe(true);
      expect(requested).toContain("https://b.example/");
      // Testing an unsaved selection must not stamp the saved domain.
      expect(db.store.apple_byod_config[0]?.validatedAt).toBe(saved);
    } finally {
      restoreFetch();
    }
  });
});

describe("Apple BYOD discovery route", () => {
  it("returns JSON with the correct content type and cache policy", async () => {
    const response = HttpServerResponse.toWeb(
      appleByodDiscoveryResponse({
        status: 200,
        body: appleByodDiscoveryDocument({ organizationId: "org-1", domain: "school.example" }),
      }),
    );

    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toContain("application/json");
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(await response.json()).toMatchObject({
      Servers: [{ Version: "mdm-byod" }],
    });
  });
});

const sha256Hex = async (value: string) => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));

  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
};

type RouteService = {
  readonly appleByodDiscovery?: (host: string) => Effect.Effect<{ status: number; body: unknown }>;
  readonly getAppleByodEnrollmentProfile?: (input: {
    readonly organizationId: string;
    readonly managedAppleAccount: string;
    readonly byodEnrollmentId: string;
  }) => Effect.Effect<{ profile: Uint8Array; filename: string }>;
};

const makeRouteHandler = (db: ReturnType<typeof makeDb>, service: RouteService) =>
  HttpRouter.toWebHandler(
    appleByodRoutes.pipe(
      Layer.provideMerge(Layer.succeed(EnterpriseServiceTag, service as never)),
      Layer.provideMerge(Layer.succeed(Db, db as never)),
      Layer.provide(HttpServer.layerServices),
    ) as never,
    { disableLogger: true },
  );

const byodConfigRow = (
  overrides: Record<string, string | number | boolean | Date | null | undefined> = {},
) => ({
  organizationId: "org-1",
  enabled: true,
  domain: "school.example",
  validatedAt: now,
  hardwareValidationRequired: false,
  hardwareValidatedAt: now,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const enrollmentRow = (
  overrides: Record<string, string | number | boolean | Date | null | undefined> = {},
) => ({
  id: "byod-1",
  organizationId: "org-1",
  managedAppleAccount: "student@school.example",
  requestHash: "request-hash",
  accountId: "account-1",
  directoryUserId: "dir-1",
  tokenHash: "token-hash",
  tokenExpiresAt: new Date(Date.now() + 60_000),
  tokenConsumedAt: null,
  challengeExpiresAt: new Date(Date.now() + 60_000),
  authorizedAt: now,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const profileService = () => ({
  getAppleByodEnrollmentProfile: () =>
    Effect.succeed({ profile: new Uint8Array([1, 2, 3]), filename: "school-byod.mobileconfig" }),
});

describe("Apple BYOD route host and token security", () => {
  it("uses the incoming Host header when no trusted public header is present", async () => {
    const hosts: string[] = [];
    const service = {
      appleByodDiscovery: (host: string) => {
        hosts.push(host);

        return Effect.succeed({
          status: 200,
          body: appleByodDiscoveryDocument({ organizationId: "org-1", domain: host }),
        });
      },
    };
    const { handler, dispose } = makeRouteHandler(makeDb(), service);

    try {
      const response = await handler(
        new Request("http://127.0.0.1:8787/.well-known/com.apple.remotemanagement", {
          headers: { host: "school.example" },
        }),
      );

      expect(response.status).toBe(200);
      expect(hosts).toEqual(["school.example"]);
    } finally {
      await dispose();
    }
  });

  it("redeems a bound token once, then rejects the replay", async () => {
    const token = "a".repeat(43);
    const tokenHash = await sha256Hex(token);
    const requestHash = await sha256Hex("request-body");
    const db = makeDb({
      apple_byod_config: [byodConfigRow()],
      apple_byod_enrollment: [enrollmentRow({ tokenHash, requestHash })],
    });
    const { handler, dispose } = makeRouteHandler(db, profileService());
    const request = () =>
      new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
        method: "POST",
        body: "request-body",
        headers: {
          host: "school.example",
          authorization: "Bearer " + token,
        },
      });

    try {
      const response = await handler(
        new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
          method: "POST",
          body: "request-body",
          headers: {
            host: "school.example",
            authorization: "Bearer " + token,
          },
        }),
      );

      expect(response.status).toBe(200);
      expect(response.headers.get("content-type")).toContain("application/x-apple-aspen-config");

      expect((await handler(request())).status).toBe(401);
    } finally {
      await dispose();
    }
  });

  it("answers typed profile failures with their own status instead of one generic 503", async () => {
    const token = "c".repeat(43);
    const tokenHash = await sha256Hex(token);
    const requestHash = await sha256Hex("request-body");
    const db = makeDb({
      apple_byod_config: [byodConfigRow()],
      apple_byod_enrollment: [enrollmentRow({ tokenHash, requestHash })],
    });
    const notConfigured = makeRouteHandler(db, {
      getAppleByodEnrollmentProfile: () =>
        Effect.fail(
          new EnterpriseNotConfigured({
            message: "Apple push notifications are not configured for this tenant.",
          }),
        ) as never,
    });

    try {
      const response = await notConfigured.handler(
        new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
          method: "POST",
          body: "request-body",
          headers: { host: "school.example", authorization: "Bearer " + token },
        }),
      );

      expect(response.status).toBe(503);
      expect(await response.text()).toContain("Apple push notifications");
    } finally {
      await notConfigured.dispose();
    }

    const other = makeDb({
      apple_byod_config: [byodConfigRow()],
      apple_byod_enrollment: [enrollmentRow({ tokenHash, requestHash })],
    });
    const missingTenant = makeRouteHandler(other, {
      getAppleByodEnrollmentProfile: () =>
        Effect.fail(new EnterpriseNotFound({ message: "Tenant not found." })) as never,
    });

    try {
      const response = await missingTenant.handler(
        new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
          method: "POST",
          body: "request-body",
          headers: { host: "school.example", authorization: "Bearer " + token },
        }),
      );

      expect(response.status).toBe(404);
      expect(await response.text()).toBe("Tenant not found.");
    } finally {
      await missingTenant.dispose();
    }
  });

  it("maps other typed profile failures to their own status", async () => {
    const token = "d".repeat(43);
    const tokenHash = await sha256Hex(token);
    const requestHash = await sha256Hex("request-body");
    const cases = [
      {
        error: new EnterpriseForbidden({ message: "Forbidden profile." }),
        status: 403,
        text: "Forbidden profile.",
      },
      {
        error: new EnterpriseConflict({ message: "Enrollment already finished." }),
        status: 409,
        text: "Enrollment already finished.",
      },
      {
        error: new EnterpriseBadRequest({ message: "The profile request is malformed." }),
        status: 400,
        text: "The profile request is malformed.",
      },
      {
        error: new EnterpriseInternal({
          message: "SQL exploded while signing the profile.",
        }),
        status: 503,
        text: "The BYOD enrollment service is temporarily unavailable.",
      },
    ];

    for (const testCase of cases) {
      const db = makeDb({
        apple_byod_config: [byodConfigRow()],
        apple_byod_enrollment: [enrollmentRow({ tokenHash, requestHash })],
      });
      const { handler, dispose } = makeRouteHandler(db, {
        getAppleByodEnrollmentProfile: () => Effect.fail(testCase.error) as never,
      });

      try {
        const response = await handler(
          new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
            method: "POST",
            body: "request-body",
            headers: { host: "school.example", authorization: "Bearer " + token },
          }),
        );

        expect(response.status, testCase.error._tag).toBe(testCase.status);
        const body = await response.text();

        if (testCase.status === 503) {
          expect(body).toContain(testCase.text);
          expect(body).toContain("Reference: byod-");
        } else {
          expect(body).toBe(testCase.text);
        }
      } finally {
        await dispose();
      }
    }
  });

  it("rejects an expired, consumed, wrong-tenant or wrong-body token", async () => {
    const token = "b".repeat(43);
    const tokenHash = await sha256Hex(token);
    const requestHash = await sha256Hex("request-body");
    const cases: Array<{
      name: string;
      rows: Record<string, string | number | boolean | Date | null | undefined>;
      org?: string;
      body?: string;
    }> = [
      {
        name: "expired",
        rows: { tokenExpiresAt: new Date(Date.now() - 1) },
      },
      { name: "consumed", rows: { tokenConsumedAt: now } },
      {
        name: "wrong tenant",
        rows: {},
        org: "org-2",
      },
      { name: "wrong body", rows: {}, body: "other-body" },
    ];

    for (const testCase of cases) {
      const db = makeDb({
        apple_byod_config: [byodConfigRow(), byodConfigRow({ organizationId: "org-2" })],
        apple_byod_enrollment: [enrollmentRow({ tokenHash, requestHash, ...testCase.rows })],
      });
      const { handler, dispose } = makeRouteHandler(db, profileService());

      try {
        const response = await handler(
          new Request(
            "https://school.example/mdm/apple/byod/" + (testCase.org ?? "org-1") + "/enroll",
            {
              method: "POST",
              body: testCase.body ?? "request-body",
              headers: { host: "school.example", authorization: "Bearer " + token },
            },
          ),
        );

        expect(response.status, testCase.name).toBe(401);
      } finally {
        await dispose();
      }
    }
  });

  it("returns a device challenge with the authorize URL on first use", async () => {
    const db = makeDb({ apple_byod_config: [byodConfigRow()] });
    const { handler, dispose } = makeRouteHandler(db, profileService());

    try {
      const response = await handler(
        new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
          method: "POST",
          body: "request-body",
          headers: { host: "school.example" },
        }),
      );
      const challenge = response.headers.get("www-authenticate") ?? "";

      expect(response.status).toBe(401);
      expect(challenge).toContain('method="apple-as-web"');
      expect(challenge).toContain("school.example/mdm/apple/byod/authorize");
      expect(db.store.apple_byod_enrollment).toHaveLength(1);
    } finally {
      await dispose();
    }
  });

  it("enforces the body limit while reading the stream", async () => {
    const db = makeDb({ apple_byod_config: [byodConfigRow()] });
    const { handler, dispose } = makeRouteHandler(db, profileService());

    try {
      const response = await handler(
        new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
          method: "POST",
          body: "x".repeat(70 * 1024),
          headers: { host: "school.example" },
        }),
      );

      expect(response.status).toBe(413);
    } finally {
      await dispose();
    }
  });

  it("counts concurrent requests by verified address despite spoofed forwarding headers", async () => {
    const db = makeDb({ apple_byod_config: [byodConfigRow()] });
    const { handler, dispose } = makeRouteHandler(db, profileService());

    try {
      const responses = await Promise.all(
        Array.from({ length: 40 }, (_, index) =>
          handler(
            new Request("https://school.example/mdm/apple/byod/org-1/enroll", {
              method: "POST",
              body: "request-body",
              headers: {
                host: "school.example",
                "x-mattrax-client-address": "203.0.113.42",
                "cf-connecting-ip": `198.51.100.${index + 1}`,
                "x-forwarded-for": `10.0.0.${index + 1}`,
              },
            }),
          ),
        ),
      );
      const statuses = responses.map((response) => response.status);

      expect(statuses.filter((status) => status === 401)).toHaveLength(30);
      expect(statuses.filter((status) => status === 429)).toHaveLength(10);
      expect(db.store.apple_byod_enrollment).toHaveLength(30);
    } finally {
      await dispose();
    }
  });
});

describe("Apple BYOD discovery probe", () => {
  const discoveryUrl = (domain: string) =>
    new URL("https://" + domain + "/.well-known/com.apple.remotemanagement");

  it("fails a hanging hop with a typed timeout", async () => {
    const fetchImpl = (() => new Promise<Response>(() => {})) satisfies typeof globalThis.fetch;

    const error = await Effect.runPromise(
      Effect.flip(
        fetchAppleByodDiscoveryHop(discoveryUrl("b.example"), {
          timeoutMs: 20,
          retryAttempts: 0,
        }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
      ),
    );

    expect(error).toBeInstanceOf(AppleByodDiscoveryError);
    expect(error).toMatchObject({ _tag: "AppleByodDiscoveryError", reason: "timeout" });
  });

  it("keeps the last hop's diagnostics when a later hop fails", async () => {
    let calls = 0;

    const fetchImpl = (async () => {
      calls += 1;

      if (calls === 1)
        return new Response("<html>redirect</html>", {
          status: 302,
          headers: { location: "https://b.example/next", "content-type": "text/html" },
        });

      throw new TypeError("network down");
    }) satisfies typeof globalThis.fetch;

    const report = await Effect.runPromise(
      probeAppleByodDiscovery({
        organizationId: "org-1",
        domain: "b.example",
        timeoutMs: 1_000,
        retryAttempts: 0,
      }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
    );

    expect(report.ok).toBe(false);
    expect(report.status).toBe("302");
    expect(report.contentType).toBe("text/html");
    expect(report.body).toContain("redirect");
    expect(report.errors.join(" ")).toContain("Could not reach https://b.example/");
  });

  it("retries a transient transport failure before reporting the document", async () => {
    let calls = 0;

    const fetchImpl = (async () => {
      calls += 1;

      if (calls === 1) throw new TypeError("network down");

      return new Response(appleByodDocumentJson({ organizationId: "org-1", domain: "b.example" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) satisfies typeof globalThis.fetch;

    const report = await Effect.runPromise(
      probeAppleByodDiscovery({
        organizationId: "org-1",
        domain: "b.example",
        timeoutMs: 1_000,
        retryAttempts: 1,
      }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
    );

    expect(calls).toBe(2);
    expect(report.ok).toBe(true);
  });

  it("treats a body-less response as empty diagnostics", async () => {
    const fetchImpl = (async () =>
      new Response(null, {
        status: 204,
        headers: { "content-type": "application/json" },
      })) satisfies typeof globalThis.fetch;

    const hop = await Effect.runPromise(
      fetchAppleByodDiscoveryHop(discoveryUrl("b.example"), {
        timeoutMs: 1_000,
        retryAttempts: 0,
      }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
    );

    expect(hop).toEqual({
      status: 204,
      location: undefined,
      contentType: "application/json",
      text: "",
    });
  });

  it("accepts a discovery body at exactly the byte cap", async () => {
    const fetchImpl = (async () =>
      new Response("x".repeat(APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES), {
        status: 200,
        headers: { "content-type": "application/json" },
      })) satisfies typeof globalThis.fetch;

    const hop = await Effect.runPromise(
      fetchAppleByodDiscoveryHop(discoveryUrl("b.example"), {
        timeoutMs: 1_000,
        retryAttempts: 0,
      }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
    );

    expect(hop.text).toHaveLength(APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES);
  });

  it("cancels the response stream once the byte cap is crossed", async () => {
    let pulls = 0;
    let cancelled = false;
    const stream = new ReadableStream<Uint8Array>({
      pull(controller) {
        pulls += 1;
        controller.enqueue(new Uint8Array(1_024).fill(120));
      },
      cancel() {
        cancelled = true;
      },
    });
    const fetchImpl = (async () =>
      new Response(stream, {
        status: 200,
        headers: { "content-type": "application/json" },
      })) satisfies typeof globalThis.fetch;

    const error = await Effect.runPromise(
      Effect.flip(
        fetchAppleByodDiscoveryHop(discoveryUrl("b.example"), {
          timeoutMs: 1_000,
          retryAttempts: 0,
        }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
      ),
    );

    await Promise.resolve();

    expect(error).toMatchObject({ reason: "body" });
    expect(cancelled).toBe(true);
    // 64 KiB at 1 KiB per pull; an abandoned stream must not keep pulling.
    expect(pulls).toBeLessThan(128);
  });

  it("does not retry a deterministic oversized body", async () => {
    let calls = 0;
    const fetchImpl = (async () => {
      calls += 1;

      return new Response("x".repeat(APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES + 1), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }) satisfies typeof globalThis.fetch;

    await Effect.runPromise(
      Effect.flip(
        fetchAppleByodDiscoveryHop(discoveryUrl("b.example"), {
          timeoutMs: 1_000,
        }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
      ),
    );

    expect(calls).toBe(1);
  });

  it("abandons a discovery body before it exceeds the byte cap", async () => {
    const fetchImpl = (async () =>
      new Response(
        JSON.stringify({ Servers: [], padding: "x".repeat(APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES) }),
        {
          status: 200,
          headers: { "content-type": "application/json" },
        },
      )) satisfies typeof globalThis.fetch;

    const error = await Effect.runPromise(
      Effect.flip(
        fetchAppleByodDiscoveryHop(discoveryUrl("b.example"), {
          timeoutMs: 1_000,
          retryAttempts: 0,
        }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
      ),
    );

    expect(error).toBeInstanceOf(AppleByodDiscoveryError);
    expect(error).toMatchObject({ reason: "body" });
    expect(error.message).toContain("exceeded");
  });

  it("reports an oversized discovery document as a failed probe", async () => {
    const fetchImpl = (async () =>
      new Response("x".repeat(APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES + 1), {
        status: 200,
        headers: { "content-type": "application/json" },
      })) satisfies typeof globalThis.fetch;

    const report = await Effect.runPromise(
      probeAppleByodDiscovery({
        organizationId: "org-1",
        domain: "b.example",
        timeoutMs: 1_000,
        retryAttempts: 0,
      }).pipe(Effect.provideService(FetchHttpClient.Fetch, fetchImpl)),
    );

    expect(report.ok).toBe(false);
    expect(report.errors.join(" ")).toContain("exceeded");
  });
});
