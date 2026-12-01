import { Effect, Layer, Stream } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import {
  EnterpriseAuth,
  EnterpriseUnauthorized,
  encodeRealtimeTokenFrame,
} from "@mattrax/enterprise-domain";
import {
  REALTIME_STREAM_TOKEN_TTL_MS,
  authorizeRealtimeStreamToken,
  authorizeRealtimeTenant,
  latestRealtimeSeq,
  readRealtimeBatch,
  realtimeEventStream,
  realtimeRoutes,
  signRealtimeStreamToken,
  verifyRealtimeStreamToken,
} from "../src/realtimeRoutes.js";
import { makeDb } from "./helpers.js";

const now = new Date("2026-06-01T12:00:00.000Z");

type TestAccount = {
  id: string;
  name: string;
  email: string;
  emailVerified: boolean;
  image: null;
  createdAt: Date;
  updatedAt: Date;
  totpEnabled: boolean;
  passkeyEnabled: boolean;
  disabled: boolean;
  authRevision: string;
};

const account = (overrides: Partial<TestAccount> = {}): TestAccount => ({
  id: "account-1",
  name: "Owner",
  email: "owner@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
  totpEnabled: false,
  passkeyEnabled: false,
  disabled: false,
  authRevision: "revision-1",
  ...overrides,
});

const organization = (id: string, requireMfa = false) => ({
  id,
  name: `Tenant ${id}`,
  slug: id,
  logo: null,
  displayName: null,
  supportEmail: null,
  brandColor: null,
  metadata: null,
  requireMfa,
  scriptsEnabled: true,
  stripeCustomerId: null,
  onboardingFollowUpSentAt: null,
  createdAt: now,
  updatedAt: now,
});

const addSession = (db: ReturnType<typeof makeDb>, accountId: string) => {
  db.store.auth_sessions.push({
    sessionId: "session-1",
    subjectId: accountId,
    digest: "digest-1",
    securityRevision: "revision-1",
    issuedAt: now.getTime(),
    expiresAt: now.getTime() + 60 * 60 * 1000,
    absoluteExpiresAt: now.getTime() + 24 * 60 * 60 * 1000,
    record: "{}",
  });
};

const member = (
  accountId: string,
  organizationId: string,
  role = "owner",
  customRoleId: string | null = null,
) => ({
  id: `member-${accountId}-${organizationId}`,
  organizationId,
  accountId,
  role,
  customRoleId,
  createdAt: now,
  updatedAt: now,
});

type RealtimeTestSession = {
  readonly user: TestAccount;
  readonly apiToken?: { readonly tenantId?: string | null; readonly scopes?: string[] | null };
  readonly oauth?: { readonly scopes?: string[] };
};

const authFor = (
  resolved: RealtimeTestSession | undefined,
  failure?: EnterpriseUnauthorized,
): EnterpriseAuth["Service"] => {
  // SAFETY: these boundary tests drive only requireUser; the authorisation
  // helper never calls the remaining auth methods.
  // oxlint-disable-next-line quality/no-chained-type-assertions -- Only requireUser is exercised by these boundary tests.
  return {
    requireUser: () => (failure === undefined ? Effect.succeed(resolved) : Effect.fail(failure)),
  } as unknown as EnterpriseAuth["Service"];
};

const authorize = (
  db: ReturnType<typeof makeDb>,
  auth: EnterpriseAuth["Service"],
  tenantId = "tenant-1",
) => Effect.runPromise(authorizeRealtimeTenant({ db, auth, tenantId, headers: {} }));

const seedTenant = (
  db: ReturnType<typeof makeDb>,
  options: { account?: Partial<TestAccount>; requireMfa?: boolean; role?: string } = {},
) => {
  const user = account(options.account);

  db.store.account.push(user);
  db.store.organization.push(organization("tenant-1", options.requireMfa ?? false));
  db.store.member.push(member(user.id, "tenant-1", options.role ?? "owner"));
  addSession(db, user.id);

  return user;
};

describe("authorizeRealtimeTenant", () => {
  it("allows a verified owner", async () => {
    const db = makeDb();
    const user = seedTenant(db);

    await expect(authorize(db, authFor({ user }))).resolves.toMatchObject({
      allowed: true,
      accountId: user.id,
      credential: "session",
    });
  });

  it("rejects an unauthenticated caller with 401", async () => {
    const db = makeDb();

    await expect(
      authorize(db, authFor(undefined, new EnterpriseUnauthorized({ message: "no session" }))),
    ).resolves.toMatchObject({ allowed: false, status: 401 });
  });

  it("rejects an unverified account with 403", async () => {
    const db = makeDb();
    const user = seedTenant(db, { account: { emailVerified: false } });

    await expect(authorize(db, authFor({ user }))).resolves.toMatchObject({
      allowed: false,
      status: 403,
    });
  });

  it("reports a missing membership as 404 so tenants cannot be probed", async () => {
    const db = makeDb();
    const user = account();

    db.store.account.push(user);
    db.store.organization.push(organization("tenant-1"));

    await expect(authorize(db, authFor({ user }))).resolves.toMatchObject({
      allowed: false,
      status: 404,
    });
  });

  it("reports a tenant-bound token used on another tenant as 404", async () => {
    const db = makeDb();
    const user = seedTenant(db);

    await expect(
      authorize(db, authFor({ user, apiToken: { tenantId: "tenant-2", scopes: null } })),
    ).resolves.toMatchObject({ allowed: false, status: 404 });
  });

  it("denies a role without devices.read", async () => {
    const db = makeDb();
    const user = seedTenant(db);

    db.store.tenant_role.push({
      id: "role-read",
      organizationId: "tenant-1",
      name: "Read only tenant",
      description: null,
      permissions: ["tenant.read"],
      createdByAccountId: null,
      createdAt: now,
      updatedAt: now,
    });
    db.store.member[0]!.customRoleId = "role-read";

    await expect(authorize(db, authFor({ user }))).resolves.toMatchObject({
      allowed: false,
      status: 403,
    });
  });

  it("denies a narrowed token without devices.read", async () => {
    const db = makeDb();
    const user = seedTenant(db);

    await expect(
      authorize(db, authFor({ user, apiToken: { tenantId: "tenant-1", scopes: ["tenant.read"] } })),
    ).resolves.toMatchObject({ allowed: false, status: 403 });
  });

  it("allows a token scoped to devices.read for its own tenant", async () => {
    const db = makeDb();
    const user = seedTenant(db, { role: "auditor" });

    await expect(
      authorize(
        db,
        authFor({ user, apiToken: { tenantId: "tenant-1", scopes: ["devices.read"] } }),
      ),
    ).resolves.toMatchObject({ allowed: true });
  });

  it("enforces a tenant-wide MFA requirement", async () => {
    const db = makeDb();
    const user = seedTenant(db, { requireMfa: true });

    await expect(authorize(db, authFor({ user }))).resolves.toMatchObject({
      allowed: false,
      status: 403,
    });
  });

  it("allows an MFA-enrolled member of an MFA tenant", async () => {
    const db = makeDb();
    const user = seedTenant(db, { requireMfa: true, account: { totpEnabled: true } });

    await expect(authorize(db, authFor({ user }))).resolves.toMatchObject({ allowed: true });
  });
});

const streamSecret = "realtime-stream-test-secret";

const signStream = (overrides: {
  tenantId?: string;
  authRevision?: string;
  now?: number;
} = {}) =>
  Effect.runPromise(
    signRealtimeStreamToken({
      secret: streamSecret,
      accountId: "account-1",
      tenantId: overrides.tenantId ?? "tenant-1",
      authRevision: overrides.authRevision ?? "revision-1",
      sessionId: "session-1",
      now: overrides.now ?? now.getTime(),
    }),
  );

describe("realtime stream tokens", () => {
  it("round-trips a token only for the tenant it was signed for", async () => {
    const signed = await signStream();

    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(streamSecret, signed.token, "tenant-1", now.getTime()),
      ),
    ).resolves.toEqual({
      accountId: "account-1",
      tenantId: "tenant-1",
      authRevision: "revision-1",
      sessionId: "session-1",
      expiresAt: signed.expiresAt,
    });

    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(streamSecret, signed.token, "tenant-2", now.getTime()),
      ),
    ).resolves.toBeUndefined();

    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(
          "another-secret",
          signed.token,
          "tenant-1",
          now.getTime(),
        ),
      ),
    ).resolves.toBeUndefined();
  });

  it("expires and cannot be extended by the client", async () => {
    const signed = await signStream();

    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(
          streamSecret,
          signed.token,
          "tenant-1",
          signed.expiresAt + 1,
        ),
      ),
    ).resolves.toBeUndefined();

    expect(signed.expiresAt - now.getTime()).toBe(REALTIME_STREAM_TOKEN_TTL_MS);
  });

  it("delivers the token through a named SSE frame", () => {
    expect(encodeRealtimeTokenFrame("signed-stream-token")).toBe(
      "event: realtime-token\ndata: signed-stream-token\n\n",
    );
  });

  it("authorizes a reconnect and enforces revocation", async () => {
    const db = makeDb();
    seedTenant(db);

    const signed = await signStream();
    const authorizeToken = (token = signed.token, tenantId = "tenant-1") =>
      Effect.runPromise(
        authorizeRealtimeStreamToken({
          db,
          secret: streamSecret,
          tenantId,
          token,
          now: now.getTime(),
        }),
      );

    await expect(authorizeToken()).resolves.toMatchObject({
      allowed: true,
      accountId: "account-1",
      credential: "stream-token",
    });

    // A security change bumps the account revision, revoking the token.
    db.store.account[0]!.authRevision = "revision-2";

    await expect(authorizeToken()).resolves.toMatchObject({
      allowed: false,
      status: 401,
    });

    // A removed membership is indistinguishable from a missing tenant.
    db.store.account[0]!.authRevision = "revision-1";
    db.store.member.length = 0;

    await expect(authorizeToken()).resolves.toMatchObject({
      allowed: false,
      status: 404,
    });

    // Re-adding the membership but revoking the bound session also refuses it,
    // even though authRevision did not change.
    seedTenant(db);
    db.store.account[0]!.authRevision = "revision-1";
    db.store.auth_sessions.length = 0;

    await expect(authorizeToken()).resolves.toMatchObject({
      allowed: false,
      status: 401,
    });
  });

  it("rechecks tenant MFA and role permission on reconnect", async () => {
    const db = makeDb();
    const user = seedTenant(db, { requireMfa: true });

    const signed = await signStream();
    const authorizeToken = () =>
      Effect.runPromise(
        authorizeRealtimeStreamToken({
          db,
          secret: streamSecret,
          tenantId: "tenant-1",
          token: signed.token,
          now: now.getTime(),
        }),
      );

    await expect(authorizeToken()).resolves.toMatchObject({ allowed: false, status: 403 });

    // Enrolling a factor lets the same token through without re-minting.
    db.store.account[0]!.totpEnabled = true;
    await expect(authorizeToken()).resolves.toMatchObject({ allowed: true });

    // A demoted role is enforced on the next reconnect.
    db.store.member[0]!.customRoleId = "role-read";
    db.store.tenant_role.push({
      id: "role-read",
      organizationId: "tenant-1",
      name: "Read only",
      description: null,
      permissions: ["tenant.read"],
      createdByAccountId: null,
      createdAt: now,
      updatedAt: now,
    });

    await expect(authorizeToken()).resolves.toMatchObject({ allowed: false, status: 403 });
    expect(user.id).toBe("account-1");
  });

  it("refuses a token after the account is disabled", async () => {
    const db = makeDb();
    seedTenant(db);

    const signed = await signStream();
    db.store.account[0]!.disabled = true;

    await expect(
      Effect.runPromise(
        authorizeRealtimeStreamToken({
          db,
          secret: streamSecret,
          tenantId: "tenant-1",
          token: signed.token,
          now: now.getTime(),
        }),
      ),
    ).resolves.toMatchObject({ allowed: false, status: 401 });
  });
});

const origin = "https://enterprise.test";

const sessionAuth = (
  user: TestAccount,
  credential: "session" | "api-token" = "session",
): EnterpriseAuth["Service"] => {
  // SAFETY: these boundary tests drive only requireUser; the route never calls
  // the remaining auth methods.
  // oxlint-disable-next-line quality/no-chained-type-assertions -- Only requireUser is exercised.
  return {
    requireUser: () =>
      Effect.succeed(
        credential === "session"
          ? {
              user,
              session: { sessionId: "session-1", subjectId: user.id, claims: {} },
            }
          : {
              user,
              apiToken: {
                id: "token-1",
                accountId: user.id,
                name: "Test token",
                scopes: null,
                tenantId: "tenant-1",
              },
            },
      ),
  } as unknown as EnterpriseAuth["Service"];
};

const makeRealtimeHttpHandler = (
  db: ReturnType<typeof makeDb>,
  auth: EnterpriseAuth["Service"],
) =>
  HttpRouter.toWebHandler(
    realtimeRoutes({
      authSecret: streamSecret,
      // End the stream immediately; the token frame is still the first chunk.
      maxConnectionMs: 0,
      pollIntervalMs: 0,
    }).pipe(
      Layer.provideMerge(Layer.succeed(Db, db as never)),
      Layer.provideMerge(Layer.succeed(EnterpriseAuth, auth)),
      Layer.provide(HttpServer.layerServices),
    ) as never,
    { disableLogger: true },
  ).handler;

const realtimeRequest = (tenantId: string, query = "") =>
  new Request(`${origin}/api/v1/tenants/${tenantId}/realtime${query}`, {
    headers: { cookie: "__Host-mattrax_session=test" },
  });

const tokenFromBody = (body: string): string | undefined =>
  /event: realtime-token\ndata: ([^\n]+)\n\n/.exec(body)?.[1];

describe("realtime route token flow", () => {
  it("refuses a forged token without bypassing authentication", async () => {
    const db = makeDb();
    const user = seedTenant(db);
    const handler = makeRealtimeHttpHandler(
      db,
      authFor(undefined, new EnterpriseUnauthorized({ message: "no session" })),
    );

    // A structurally valid token body signed with the wrong secret.
    const forged = await Effect.runPromise(
      signRealtimeStreamToken({
        secret: "wrong-secret",
        accountId: user.id,
        tenantId: "tenant-1",
        authRevision: user.authRevision,
        sessionId: "session-1",
      }),
    );

    const response = await handler(
      realtimeRequest("tenant-1", `?token=${encodeURIComponent(forged.token)}`),
    );

    expect(response.status).toBe(401);
    expect(user.id).toBe("account-1");
  });

  it("mints a token only after a session credential authenticates", async () => {
    const db = makeDb();
    const user = seedTenant(db);
    const handler = makeRealtimeHttpHandler(db, sessionAuth(user));

    const response = await handler(realtimeRequest("tenant-1"));
    const body = await response.text();
    const token = tokenFromBody(body);

    expect(response.status).toBe(200);
    // The token is the first (and, with the stream capped at zero, only) frame.
    expect(body.startsWith("event: realtime-token\ndata: ")).toBe(true);
    expect(token).toBeDefined();
    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(streamSecret, token!, "tenant-1", Date.now()),
      ),
    ).resolves.toMatchObject({ accountId: user.id, sessionId: "session-1" });
  });

  it("does not mint for an API-token credential", async () => {
    const db = makeDb();
    const user = seedTenant(db);
    const handler = makeRealtimeHttpHandler(db, sessionAuth(user, "api-token"));

    const response = await handler(realtimeRequest("tenant-1"));
    const body = await response.text();

    expect(response.status).toBe(200);
    expect(tokenFromBody(body)).toBeUndefined();
  });

  it("falls back to a valid cookie when the token is expired", async () => {
    const db = makeDb();
    const user = seedTenant(db);
    const handler = makeRealtimeHttpHandler(db, sessionAuth(user));

    const expired = await Effect.runPromise(
      signRealtimeStreamToken({
        secret: streamSecret,
        accountId: user.id,
        tenantId: "tenant-1",
        authRevision: user.authRevision,
        sessionId: "session-1",
        now: Date.now() - REALTIME_STREAM_TOKEN_TTL_MS - 1_000,
      }),
    );

    const response = await handler(
      realtimeRequest("tenant-1", `?token=${encodeURIComponent(expired.token)}`),
    );
    const body = await response.text();
    const fresh = tokenFromBody(body);

    expect(response.status).toBe(200);
    expect(fresh).toBeDefined();
    expect(fresh).not.toBe(expired.token);
  });

  it("falls back when a tenant-A token is used on tenant B", async () => {
    const db = makeDb();
    const user = seedTenant(db);

    // The caller is also a member of tenant B, so the fallback authentication
    // succeeds — but it must mint a token for B, never reuse A's.
    db.store.organization.push(organization("tenant-2"));
    db.store.member.push(member(user.id, "tenant-2"));

    const handler = makeRealtimeHttpHandler(db, sessionAuth(user));
    const forA = await Effect.runPromise(
      signRealtimeStreamToken({
        secret: streamSecret,
        accountId: user.id,
        tenantId: "tenant-1",
        authRevision: user.authRevision,
        sessionId: "session-1",
      }),
    );

    const response = await handler(
      realtimeRequest("tenant-2", `?token=${encodeURIComponent(forA.token)}`),
    );
    const body = await response.text();
    const forB = tokenFromBody(body);

    expect(response.status).toBe(200);
    expect(forB).toBeDefined();
    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(streamSecret, forB!, "tenant-2", Date.now()),
      ),
    ).resolves.toMatchObject({ tenantId: "tenant-2" });
    await expect(
      Effect.runPromise(
        verifyRealtimeStreamToken(streamSecret, forB!, "tenant-1", Date.now()),
      ),
    ).resolves.toBeUndefined();
  });
});

describe("readRealtimeBatch", () => {
  const eventRow = (seq: number, organizationId: string, kind = "device.checkin") => ({
    seq,
    organizationId,
    kind,
    deviceId: `device-${organizationId}`,
    protocol: "apple",
    createdAt: new Date(now.getTime() + seq * 1_000),
  });

  it("never returns another tenant's events", async () => {
    const db = makeDb();

    db.store.realtime_event.push(
      eventRow(1, "tenant-1"),
      eventRow(2, "tenant-2"),
      eventRow(3, "tenant-1", "device.command"),
    );

    const batch = await Effect.runPromise(readRealtimeBatch(db, "tenant-1", 0));

    expect(batch.events.map((event) => event.seq)).toEqual([1, 3]);
    expect(batch.lastSeq).toBe(3);

    for (const event of batch.events) expect(event.deviceId).toBe("device-tenant-1");
  });

  it("honours the exclusive cursor and limit", async () => {
    const db = makeDb();

    for (let seq = 1; seq <= 5; seq++) db.store.realtime_event.push(eventRow(seq, "tenant-1"));

    const batch = await Effect.runPromise(readRealtimeBatch(db, "tenant-1", 2, 2));

    expect(batch.events.map((event) => event.seq)).toEqual([3, 4]);
    expect(batch.lastSeq).toBe(4);
  });

  it("streams bounded SSE frames for one tenant only", async () => {
    const db = makeDb();

    db.store.realtime_event.push(
      eventRow(1, "tenant-2"),
      eventRow(2, "tenant-1"),
      eventRow(3, "tenant-1", "device.command"),
      eventRow(4, "tenant-1"),
    );

    const stream = realtimeEventStream({
      db,
      tenantId: "tenant-1",
      after: 0,
      sleep: () => Effect.void,
      batchSize: 1,
      maxEvents: 2,
    });

    const chunks = await Effect.runPromise(Stream.runCollect(stream));
    const bytes = Array.from(chunks).flatMap((chunk) => Array.from(chunk));
    const body = new TextDecoder().decode(Uint8Array.from(bytes));

    // Two frames, oldest first, with the cursor as the SSE id.
    expect(body.match(/id: /g)).toHaveLength(2);
    expect(body).toContain("id: 2");
    expect(body).toContain("id: 3");
    // The other tenant's event never appears, even at a lower sequence.
    expect(body).not.toContain("id: 1\n");
    expect(body).not.toContain("device-tenant-2");
    expect(body.endsWith("\n\n")).toBe(true);
  });

  it("reports the tenant's head cursor", async () => {
    const db = makeDb();

    db.store.realtime_event.push(eventRow(4, "tenant-1"), eventRow(9, "tenant-2"));

    await expect(Effect.runPromise(latestRealtimeSeq(db, "tenant-1"))).resolves.toBe(4);
    await expect(Effect.runPromise(latestRealtimeSeq(db, "tenant-3"))).resolves.toBe(0);
  });
});
