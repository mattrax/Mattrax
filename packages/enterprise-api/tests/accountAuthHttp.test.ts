import { Effect, Layer } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { HttpApi, HttpApiBuilder } from "effect/http-api";
import { beforeEach, describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import {
  EnterpriseAuth,
  EnterpriseForbidden,
  EnterpriseService,
  enterpriseAccountApi,
  enterpriseApi,
  enterpriseWindowsApi,
} from "@mattrax/enterprise-domain";
import { makeEnterpriseAuthLive } from "@mattrax/enterprise-backend";
import { signStepUpGrant } from "../../enterprise-backend/src/Account/stepUp.ts";
import { resetSessionContextCache } from "../../enterprise-backend/src/Account/sessions.ts";
import {
  createEnterpriseService,
  enterpriseAccountHandlers,
  enterpriseHandlers,
  enterpriseWindowsHandlers,
} from "@mattrax/enterprise-api";
import {
  makeDb,
  makeHttpHandler,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
  publicWebhookAddressLookup,
} from "./helpers.js";
import { enterpriseSecurityHeaders } from "../../../apps/web/src/lib/enterprise-headers.ts";

const origin = "https://enterprise.test";
const authSecret = "account-auth-http-test-secret";
const email = "owner@example.com";

// Sign-in capture is cached in module state so it can survive requests.
beforeEach(() => resetSessionContextCache());

const sha256Hex = async (value: string) =>
  Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value))),
    (byte) => byte.toString(16).padStart(2, "0"),
  ).join("");

const sha256Base64Url = async (value: string) =>
  btoa(
    String.fromCharCode(
      ...new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value))),
    ),
  )
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");

const accountRow = () => ({
  id: "user-1",
  name: "Owner",
  email,
  emailVerified: true,
  disabled: false,
  source: "manual",
  welcomeEmailSentAt: null,
  defaultTenantId: null,
  createdAt: new Date(),
  updatedAt: new Date(),
});

const apiTokenRow = async (raw: string) => ({
  id: "token-read",
  accountId: "user-1",
  name: "Monitor",
  tokenPrefix: raw.slice(0, 12),
  tokenHash: await sha256Hex(raw),
  scopes: ["read"],
  tenantId: null,
  lastUsedAt: null,
  expiresAt: null,
  revokedAt: null,
  createdAt: new Date(),
  updatedAt: new Date(),
});

const oauthRows = async (raw: string, scopes: ReadonlyArray<string> = ["mcp"]) => {
  const now = new Date();

  return {
    mcp_oauth_client: [
      {
        id: "client-1",
        name: "Test MCP client",
        redirectUris: ["https://client.test/callback"],
        createdAt: now,
        lastUsedAt: null,
      },
    ],
    mcp_oauth_connection: [
      {
        id: "connection-1",
        accountId: "user-1",
        clientId: "client-1",
        scopes: [...scopes],
        lastUsedAt: null,
        lastAction: null,
        requestCount: 0,
        revokedAt: null,
        createdAt: now,
      },
    ],
    mcp_oauth_token: [
      {
        id: "oauth-token-1",
        connectionId: "connection-1",
        clientId: "client-1",
        kind: "access",
        tokenHash: await sha256Base64Url(raw),
        expiresAt: new Date(Date.now() + 60_000),
        revokedAt: null,
        lastUsedAt: null,
        createdAt: now,
      },
    ],
  };
};

type AuthCall = {
  readonly kind: "requireUser" | "requireStepUp";
  readonly request: Parameters<EnterpriseAuth["Service"]["requireUser"]>[0];
};

const makeAuthHandler = async (
  options: {
    readonly credential?: "session" | "read-token" | "oauth";
    readonly tenant?: boolean;
    readonly oauthScopes?: ReadonlyArray<string>;
  } = {},
) => {
  const now = new Date();
  const rawToken = "mtx_read_only_account_delete";
  const rawOAuthToken = "mcp_oauth_account_delete";
  const db = makeDb({
    account: [accountRow()],
    account_api_token: options.credential === "read-token" ? [await apiTokenRow(rawToken)] : [],
    ...(options.credential === "oauth"
      ? await oauthRows(rawOAuthToken, options.oauthScopes)
      : {}),
    ...(options.tenant
      ? {
          organization: [
            {
              id: "tenant-1",
              name: "Acme",
              slug: "acme",
              requireMfa: false,
              createdAt: now,
              updatedAt: now,
            },
          ],
          member: [
            {
              id: "member-1",
              organizationId: "tenant-1",
              accountId: "user-1",
              role: "owner",
              customRoleId: null,
              createdAt: now,
              updatedAt: now,
            },
          ],
        }
      : {}),
  });
  const appAuth = {
    verifySession: () => Effect.succeed({ subjectId: "user-1", sessionId: "session-1" }),
    strategies: { email: { persistence: { moduleId: "email" } } },
  };
  const appAuthService = Object.assign(Effect.succeed(appAuth), {
    strategies: appAuth.strategies,
  });
  const authLayer = makeEnterpriseAuthLive({
    // SAFETY: the fake carries only the session verifier and strategy metadata
    // exercised by these fixtures, not the full auth definition.
    appAuth: appAuthService as any,
    origin,
    authSecret,
  }).pipe(Layer.provide(Layer.succeed(Db, db))) as Layer.Layer<EnterpriseAuth>;
  const realAuth = await Effect.runPromise(
    Effect.gen(function* () {
      return yield* EnterpriseAuth;
    }).pipe(Effect.provide(authLayer)),
  );
  const calls: Array<AuthCall> = [];
  const auth = {
    ...realAuth,
    requireUser: (request: AuthCall["request"]) => {
      calls.push({ kind: "requireUser", request });

      return realAuth.requireUser(request);
    },
    requireStepUp: (
      request: AuthCall["request"],
      action: Parameters<EnterpriseAuth["Service"]["requireStepUp"]>[1],
    ) => {
      calls.push({ kind: "requireStepUp", request });

      return realAuth.requireStepUp(request, action);
    },
  };
  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: account deletion with no tenant never reaches storage.
      r2: makeTestR2(),
      auth,
      authSecret,
      webhookAddressLookup: publicWebhookAddressLookup,
    }),
  );
  const api = HttpApi.make("AccountAuthHttpTest")
    .add(enterpriseApi)
    .add(enterpriseAccountApi)
    // Mounted so the OAuth route policy is exercised on the real Windows
    // secret endpoints (LAPS, BitLocker), not just the deny-list examples.
    .add(enterpriseWindowsApi);
  const layer = HttpApiBuilder.layer(api).pipe(
    Layer.provide(
      Layer.mergeAll(
        HttpApiBuilder.group(api, "EnterpriseApi", (handlers) => enterpriseHandlers(handlers)),
        HttpApiBuilder.group(api, "EnterpriseAccount", (handlers) =>
          enterpriseAccountHandlers(handlers),
        ),
        HttpApiBuilder.group(api, "EnterpriseWindows", (handlers) =>
          enterpriseWindowsHandlers(handlers),
        ),
      ),
    ),
    Layer.provide(Layer.succeed(EnterpriseService, service)),
    Layer.provide(HttpRouter.layer),
    Layer.provide(HttpServer.layerServices),
  );

  return {
    handler: makeHttpHandler(layer),
    realAuth,
    db,
    calls,
    rawToken,
    rawOAuthToken,
  };
};

const bearerHeaders = (token: string) => ({ authorization: `Bearer ${token}` });
const sessionHeaders = (method: string, forwardedOrigin?: string) => ({
  cookie: "__Host-mattrax_session=test",
  // A browser adds Origin to unsafe fetches; SSR must forward it explicitly.
  ...(forwardedOrigin ? {} : { origin }),
  ...enterpriseSecurityHeaders(method, forwardedOrigin),
});
const jsonHeaders = (headers: Record<string, string>) => ({
  ...headers,
  "content-type": "application/json",
});

describe("native-router account authentication", () => {
  it("rejects an invalid email-change address at the API boundary", async () => {
    const { handler, db } = await makeAuthHandler();
    const response = await handler(
      new Request(`http://localhost/api/v1/account/email-change`, {
        method: "POST",
        headers: jsonHeaders(sessionHeaders("POST")),
        body: JSON.stringify({ newEmail: "nonsense" }),
      }),
    );

    expect(response.status).toBe(400);
    expect(db.store.account_email_change).toHaveLength(0);
  });

  it("denies OAuth API-token creation through canonical path", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/api/v1/account/api-tokens`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies OAuth API-token creation through uppercase path", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/API/V1/ACCOUNT/API-TOKENS`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies OAuth API-token creation through doubled slashes", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/api//v1//account//api-tokens`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies OAuth API-token creation through trailing slash", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/api/v1/account/api-tokens/`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies OAuth API-token creation through a percent-encoded segment", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/api/v1/%61ccount/api-tokens`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies OAuth API-token creation through percent-encoded uppercase segments", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/api/%76%31/%41CCOUNT/API-TOKENS/`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies OAuth API-token creation through a matrix-parameter suffix", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request(`http://localhost/api/v1/account/api-tokens;jsessionid=dummy`, {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ name: "Escalated token" }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account_api_token).toHaveLength(0);
  });

  it("denies a read-only token deletion through canonical path", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/api/v1/me`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies a read-only token deletion through uppercase path", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/API/V1/ME`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies a read-only token deletion through doubled slashes", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/api//v1//me`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies a read-only token deletion through trailing slash", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/api/v1/me/`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies a read-only token deletion through a percent-encoded segment", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/api/v1/%6De`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies a read-only token deletion through percent-encoded uppercase segments", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/api/%76%31/ME/`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies a read-only token deletion through a matrix-parameter suffix", async () => {
    const { handler, db, rawToken } = await makeAuthHandler({ credential: "read-token" });
    const response = await handler(
      new Request(`http://localhost/api/v1/me;jsessionid=dummy`, {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
    expect(db.store.account_api_token[0]).toMatchObject({ revokedAt: null });
  });

  it("denies OAuth account deletion", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({ credential: "oauth" });
    const response = await handler(
      new Request("http://localhost/api/v1/me", {
        method: "DELETE",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    expect(db.store.account).toHaveLength(1);
  });

  it("denies cookie deletion without a trusted Origin and CSRF header", async () => {
    const { handler, db } = await makeAuthHandler({ credential: "session" });
    const response = await handler(
      new Request("http://localhost/api/v1/me", {
        method: "DELETE",
        headers: jsonHeaders({ cookie: "__Host-mattrax_session=test" }),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.account).toHaveLength(1);
  });

  it("allows browser deletion with client-generated security headers", async () => {
    const { handler, db } = await makeAuthHandler({ credential: "session" });
    const response = await handler(
      new Request("http://localhost/api/v1/me", {
        method: "DELETE",
        headers: jsonHeaders(sessionHeaders("DELETE")),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ status: "ok", deletedTenants: [] });
    expect(db.store.account).toHaveLength(0);
  });

  it("allows SSR-forwarded deletion with client-generated security headers", async () => {
    const { handler, db } = await makeAuthHandler({ credential: "session" });
    const response = await handler(
      new Request("http://localhost/api/v1/me", {
        method: "DELETE",
        headers: jsonHeaders(sessionHeaders("DELETE", origin)),
        body: JSON.stringify({ confirmEmail: email }),
      }),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ status: "ok", deletedTenants: [] });
    expect(db.store.account).toHaveLength(0);
  });

  it("preserves the tenant mutation method and path for authentication", async () => {
    const { handler, calls } = await makeAuthHandler({ credential: "session", tenant: true });
    const response = await handler(
      new Request("http://localhost/api/v1/tenants/tenant-1", {
        method: "PATCH",
        headers: jsonHeaders(sessionHeaders("PATCH")),
        body: JSON.stringify({ displayName: "Acme Corp" }),
      }),
    );

    expect(response.status).toBe(200);
    expect(calls).toHaveLength(1);
    expect(calls[0]?.kind).toBe("requireUser");
    expect(calls[0]?.request).toBeInstanceOf(Request);
    const request = calls[0]!.request as Request;
    expect(request.method).toBe("PATCH");
    expect(new URL(request.url).pathname).toBe("/api/v1/tenants/tenant-1");
  });

  it("preserves the step-up method and aliased path for authentication", async () => {
    const { handler, db, calls } = await makeAuthHandler({ credential: "session" });
    const grant = await Effect.runPromise(
      signStepUpGrant(authSecret, {
        subjectId: "user-1",
        email,
        sessionId: "session-1",
        action: "api-token-create",
        method: "totp",
        expiresAtMillis: Date.now() + 60_000,
      }),
    );
    const response = await handler(
      new Request("http://localhost/api/v1/%61ccount/api-tokens", {
        method: "POST",
        headers: jsonHeaders({ ...sessionHeaders("POST"), "x-mattrax-step-up": grant }),
        body: JSON.stringify({ name: "Browser CLI", scopes: ["read"] }),
      }),
    );

    expect(response.status).toBe(200);
    expect(db.store.account_api_token).toHaveLength(1);
    expect(calls[0]?.kind).toBe("requireStepUp");
    expect(calls[0]?.request).toBeInstanceOf(Request);
    const request = calls[0]!.request as Request;
    expect(request.method).toBe("POST");
    expect(new URL(request.url).pathname).toBe("/api/v1/%61ccount/api-tokens");
  });

  it("resolves the credential once for a tenant mutation that also checks step-up", async () => {
    const { handler, db } = await makeAuthHandler({ credential: "session", tenant: true });
    const grant = await Effect.runPromise(
      signStepUpGrant(authSecret, {
        subjectId: "user-1",
        email,
        sessionId: "session-1",
        action: "tenant-mfa-policy",
        method: "totp",
        expiresAtMillis: Date.now() + 60_000,
      }),
    );

    // Warm the session descriptor so the mutation's only database reads are
    // the credential resolution itself.
    const primed = await handler(
      new Request("http://localhost/api/v1/tenants/tenant-1/security", {
        headers: sessionHeaders("GET"),
      }),
    );
    expect(primed.status).toBe(200);

    const originalFindFirst = db.query.account.findFirst;
    let accountReads = 0;
    db.query.account.findFirst = (args: any) => {
      accountReads += 1;

      return originalFindFirst(args);
    };

    try {
      const response = await handler(
        new Request("http://localhost/api/v1/tenants/tenant-1/security", {
          method: "PATCH",
          headers: jsonHeaders({ ...sessionHeaders("PATCH"), "x-mattrax-step-up": grant }),
          body: JSON.stringify({ requireMfa: false }),
        }),
      );

      expect(response.status).toBe(200);
    } finally {
      db.query.account.findFirst = originalFindFirst;
    }

    // requireTenant and requireStepUp authenticate from the same request, so
    // the credential is resolved once rather than twice.
    expect(accountReads).toBe(1);
  });

  it("denies an MCP OAuth credential the webhook route its tools never expose", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({
      credential: "oauth",
      tenant: true,
      // The credential itself is allowed to manage webhooks; only the route
      // policy stops the delegated client from reaching the endpoint.
      oauthScopes: ["webhooks.write", "tenant.read"],
    });

    const response = await handler(
      new Request("http://localhost/api/v1/tenants/tenant-1/webhooks", {
        method: "POST",
        headers: jsonHeaders(bearerHeaders(rawOAuthToken)),
        body: JSON.stringify({
          url: "https://hooks.example.com/mattrax",
          events: ["device.enrolled"],
          enabled: true,
        }),
      }),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.webhook_endpoint).toHaveLength(0);

    // The same credential still reaches routes inside the MCP policy.
    const allowed = await handler(
      new Request("http://localhost/api/v1/tenants/tenant-1/security", {
        headers: bearerHeaders(rawOAuthToken),
      }),
    );

    expect(allowed.status).toBe(200);
  });

  it("rejects a header-only OAuth lookup that has no route to evaluate", async () => {
    const { realAuth, rawOAuthToken } = await makeAuthHandler({
      credential: "oauth",
      tenant: true,
    });

    // Raw (header-only) callers have no Request, so the synthetic path is "/".
    // A delegated credential must be bound to the route it calls: fail closed.
    await expect(
      Effect.runPromise(
        realAuth.requireUser({
          headers: { authorization: `Bearer ${rawOAuthToken}` },
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);
  });

  it("denies an MCP OAuth credential a per-device secret route", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({
      credential: "oauth",
      tenant: true,
      // The credential is explicitly granted the reveal permission; the route
      // policy is what keeps the secret out of the MCP surface.
      oauthScopes: ["devices.recovery_key"],
    });

    const response = await handler(
      new Request(
        "http://localhost/api/v1/tenants/tenant-1/devices/device-1/laps-password",
        { headers: bearerHeaders(rawOAuthToken) },
      ),
    );

    expect(response.status).toBe(403);
    await expect(response.json()).resolves.toMatchObject({ _tag: "EnterpriseForbidden" });
    expect(db.store.device).toHaveLength(0);
  });

  it("keeps the MCP context bootstrap reachable with an OAuth credential", async () => {
    const { handler, rawOAuthToken } = await makeAuthHandler({ credential: "oauth", tenant: true });

    const response = await handler(
      new Request("http://localhost/api/v1/mcp/context", {
        headers: bearerHeaders(rawOAuthToken),
      }),
    );

    expect(response.status).toBe(200);

    const body = (await response.json()) as {
      readonly me: unknown;
      readonly methods: ReadonlyArray<string>;
    };
    expect(body.me).toEqual(expect.any(Object));
    // Advertised methods follow the catalogue, so the gateway never offers a
    // tool the route policy would reject.
    expect(body.methods).toContain("listDevices");
    expect(body.methods).not.toContain("createWebhookEndpoint");
    expect(body.methods).not.toContain("getDeviceLapsPassword");
  });

  it("allows a browser session to create a webhook the OAuth policy blocks", async () => {
    const { handler, db } = await makeAuthHandler({ credential: "session", tenant: true });

    const response = await handler(
      new Request("http://localhost/api/v1/tenants/tenant-1/webhooks", {
        method: "POST",
        headers: jsonHeaders(sessionHeaders("POST")),
        body: JSON.stringify({
          url: "https://hooks.example.com/mattrax",
          events: ["device.enrolled"],
          enabled: true,
        }),
      }),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({
      endpoint: expect.any(Object),
      secret: expect.stringMatching(/^whsec_/),
    });
    expect(db.store.webhook_endpoint).toHaveLength(1);
  });

  it("does not reuse one request's auth resolution for another request", async () => {
    const { handler, rawOAuthToken } = await makeAuthHandler({
      credential: "oauth",
      tenant: true,
    });
    const url = "http://localhost/api/v1/tenants/tenant-1/security";

    const allowed = await handler(new Request(url, { headers: bearerHeaders(rawOAuthToken) }));
    expect(allowed.status).toBe(200);

    // A second request resolves its own credential; an unknown token is not
    // served from the first request's memoised resolution.
    const unknown = await handler(new Request(url, { headers: bearerHeaders("mcp_at_unknown") }));
    expect(unknown.status).toBe(401);
  });

  it("rejects a credential revoked after an earlier request", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({
      credential: "oauth",
      tenant: true,
    });
    const url = "http://localhost/api/v1/tenants/tenant-1/security";

    const allowed = await handler(new Request(url, { headers: bearerHeaders(rawOAuthToken) }));
    expect(allowed.status).toBe(200);

    db.store.mcp_oauth_token[0]!.revokedAt = new Date();

    const revoked = await handler(new Request(url, { headers: bearerHeaders(rawOAuthToken) }));
    expect(revoked.status).toBe(401);
  });

  it("refreshes MCP OAuth usage timestamps at most once per window", async () => {
    const { handler, db, rawOAuthToken } = await makeAuthHandler({
      credential: "oauth",
      tenant: true,
    });
    const recent = new Date(Date.now() - 60_000);
    const stale = new Date(Date.now() - 60 * 60_000);

    db.store.mcp_oauth_token[0]!.lastUsedAt = recent;
    db.store.mcp_oauth_connection[0]!.lastUsedAt = stale;

    const call = () =>
      handler(
        new Request("http://localhost/api/v1/tenants/tenant-1/security", {
          headers: bearerHeaders(rawOAuthToken),
        }),
      );

    expect((await call()).status).toBe(200);

    // The recent token timestamp is not rewritten; the stale connection one is.
    expect(db.store.mcp_oauth_token[0]!.lastUsedAt).toEqual(recent);
    expect(db.store.mcp_oauth_connection[0]!.lastUsedAt.getTime()).toBeGreaterThan(
      stale.getTime(),
    );

    // Now only the token is stale, so only its row moves.
    const connectionUsedAt = db.store.mcp_oauth_connection[0]!.lastUsedAt;
    db.store.mcp_oauth_token[0]!.lastUsedAt = stale;

    expect((await call()).status).toBe(200);

    expect(db.store.mcp_oauth_token[0]!.lastUsedAt.getTime()).toBeGreaterThan(stale.getTime());
    expect(db.store.mcp_oauth_connection[0]!.lastUsedAt).toEqual(connectionUsedAt);
  });

  it("serves warm sessions without reading their context metadata again", async () => {
    const { handler, db } = await makeAuthHandler({ credential: "session" });
    const originalFindFirst = db.query.accountSessionContext.findFirst;
    let contextReads = 0;
    db.query.accountSessionContext.findFirst = (args: any) => {
      contextReads += 1;

      return originalFindFirst(args);
    };

    const listTokens = () =>
      handler(
        new Request("http://localhost/api/v1/account/api-tokens", {
          headers: sessionHeaders("GET"),
        }),
      );

    try {
      expect((await listTokens()).status).toBe(200);
      // The first request captures the descriptor.
      expect(contextReads).toBe(1);

      expect((await listTokens()).status).toBe(200);
    } finally {
      db.query.accountSessionContext.findFirst = originalFindFirst;
    }

    // Within the five-minute floor a warm session needs neither a read nor a
    // write for its last-used timestamp.
    expect(contextReads).toBe(1);
  });
});
