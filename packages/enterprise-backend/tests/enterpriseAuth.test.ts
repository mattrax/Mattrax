import { Effect, Exit, Layer } from "effect";
import { beforeEach, describe, expect, it } from "vitest";
import { Db, schema } from "@mattrax/enterprise-core";
import {
  EnterpriseAuth,
  EnterpriseBadRequest,
  EnterpriseConflict,
  EnterpriseForbidden,
  EnterpriseNotConfigured,
  RecoveryRejected,
  StepUpRequired,
} from "@mattrax/enterprise-domain";
import { makeEnterpriseAuthLive } from "../src/Identity/enterpriseAuth.ts";
import { makeEmailTransport } from "@mattrax/enterprise-backend";
import { signStepUpGrant } from "../src/Account/stepUp.ts";
import { resetSessionContextCache } from "../src/Account/sessions.ts";
import {
  redeemRecoveryToken,
  requestAccountRecovery,
  verifyAccountRecoveryProof,
} from "../src/Account/recovery.ts";
import { makeDb, runEffect } from "./helpers.js";

// signToken returns "<base64url payload>.<base64url HMAC-SHA256 signature>".
const SIGNED_TOKEN = /^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]{43}$/;

// Email-change links carry randomToken(): base64url of 32 random bytes.
const RANDOM_TOKEN = /^[A-Za-z0-9_-]{43}$/;

const origin = "https://enterprise.test";

const authSecret = "enterprise-auth-test-secret";

beforeEach(() => resetSessionContextCache());

const sha256 = async (value: string) =>
  Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value))),
    (byte) => byte.toString(16).padStart(2, "0"),
  ).join("");

const makeContext = (
  initial: Record<string, any[]> = {},
  options: { readonly email?: any; readonly onboardingBranding?: any } = {},
) => {
  const db = makeDb(initial);

  const appAuth = {
    verifySession: () => Effect.succeed({ subjectId: "user-1", sessionId: "session-1" }),
    strategies: { email: { persistence: { moduleId: "email" } } },
  };

  // The production value is the auth definition itself, which is both
  // Effect-like and carries the strategy metadata used when provisioning.
  const appAuthService = Object.assign(Effect.succeed(appAuth), {
    strategies: appAuth.strategies,
  });

  const Live = makeEnterpriseAuthLive({
    // SAFETY: the fake carries only `verifySession` and the strategy metadata the
    // provisioning path reads, not the full auth definition.
    appAuth: appAuthService as any,
    origin,
    authSecret,
    email: options.email,
    onboardingBranding: options.onboardingBranding,
  }).pipe(Layer.provide(Layer.succeed(Db, db)));

  const run = async <A>(work: (auth: EnterpriseAuth["Service"]) => Effect.Effect<A, any, any>) =>
    (await runEffect(
      Effect.gen(function* () {
        const auth = yield* EnterpriseAuth;

        return yield* work(auth);
      }).pipe(Effect.provide(Live)),
    )) as any;

  return { db, run };
};

const seedAccountAndTenant = () => {
  const now = new Date();

  return {
    account: [
      {
        id: "user-1",
        name: "Owner",
        email: "owner@example.com",
        emailVerified: true,
        emailVerifiedBy: null as "mattrax" | "idp" | null,
        disabled: false,
        source: "manual",
        welcomeEmailSentAt: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    organization: [
      { id: "tenant-1", name: "First", slug: "first", createdAt: now, updatedAt: now },
      { id: "tenant-2", name: "Second", slug: "second", createdAt: now, updatedAt: now },
    ],
    member: [
      {
        id: "member-1",
        organizationId: "tenant-1",
        accountId: "user-1",
        role: "owner",
        createdAt: now,
        updatedAt: now,
      },
    ],
    account_api_token: [],
  };
};

const bearer = (token: string) =>
  new Request(`${origin}/api/v1/account/api-tokens`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}` },
  });

const session = (grant?: string) => {
  const headers = new Headers({ cookie: "__Host-mattrax_session=test" });

  if (grant !== undefined) headers.set("x-mattrax-step-up", grant);

  return new Request(`${origin}/api/v1/account/api-tokens`, { headers });
};

/** Mint a grant for a browser session, as the step-up endpoints would. */
const grantFor = (action: "api-token-create" | "api-token-revoke" | "email-change") =>
  Effect.runPromise(
    signStepUpGrant(authSecret, {
      subjectId: "user-1",
      email: "owner@example.com",
      sessionId: "session-1",
      action,
      method: "totp",
      expiresAtMillis: Date.now() + 60_000,
    }),
  );

describe("enterprise API tokens", () => {
  it("creates read-only and tenant-bound tokens and lists their scope", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());
    const grant = await grantFor("api-token-create");

    const created = await run((auth) =>
      auth.createApiToken(session(grant), {
        name: "Auditor CLI",
        scopes: ["read"],
        tenantId: "tenant-1",
      }),
    );

    expect(created.token).toMatch(/^mtx_/);
    expect(created.item).toMatchObject({
      name: "Auditor CLI",
      scopes: ["read"],
      tenantId: "tenant-1",
    });
    expect(db.store.account_api_token[0]).toMatchObject({
      scopes: ["read"],
      tenantId: "tenant-1",
    });

    const listed = await run((auth) => auth.listApiTokens(session()));
    expect(listed.tokens).toEqual([
      expect.objectContaining({
        id: created.item.id,
        name: "Auditor CLI",
        scopes: ["read"],
        tenantId: "tenant-1",
      }),
    ]);
  });

  it("creates a permission-scoped token and reports its effective grant", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());
    const grant = await grantFor("api-token-create");

    const created = await run((auth) =>
      auth.createApiToken(session(grant), {
        name: "Fleet reader",
        permissions: ["devices.read", "policies.write"],
      }),
    );

    // A write permission carries its read companion.
    expect(created.item.scopes).toEqual(["devices.read", "policies.read", "policies.write"]);
    expect(created.item.permissions).toEqual(["devices.read", "policies.read", "policies.write"]);
    expect(db.store.account_api_token[0]).toMatchObject({
      scopes: ["devices.read", "policies.read", "policies.write"],
    });

    await expect(
      run((auth) =>
        auth.createApiToken(session(grant), { name: "Unknown", permissions: ["devices.explode"] }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    await expect(
      run((auth) => auth.createApiToken(session(grant), { name: "Empty", permissions: [] })),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("defaults omitted scopes to read/write and omits the tenant", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());
    const grant = await grantFor("api-token-create");

    const created = await run((auth) =>
      auth.createApiToken(session(grant), { name: "Legacy-compatible" }),
    );

    expect(created.item.scopes).toEqual(["read", "write"]);
    expect(created.item.tenantId).toBeNull();
    expect(db.store.account_api_token[0]).toMatchObject({
      scopes: ["read", "write"],
      tenantId: null,
    });

    // `write` implies `read`, matching the documented read-and-write scope.
    const writeOnly = await run((auth) =>
      auth.createApiToken(session(grant), { name: "Write", scopes: ["write"] }),
    );

    expect(writeOnly.item.scopes).toEqual(["read", "write"]);
  });

  it("rejects tenant bindings the user does not belong to and invalid scopes", async () => {
    const { run } = makeContext(seedAccountAndTenant());
    const grant = await grantFor("api-token-create");

    await expect(
      run((auth) =>
        auth.createApiToken(session(grant), {
          name: "Other tenant",
          scopes: ["read"],
          tenantId: "tenant-2",
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    await expect(
      run((auth) => auth.createApiToken(session(grant), { name: "Empty", scopes: [] })),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    await expect(
      run((auth) =>
        auth.createApiToken(session(grant), {
          name: "Unknown",
          scopes: ["admin"],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("stops a read-scoped token from mutating account security", async () => {
    const now = new Date();
    const raw = "mtx_read_only_mutation";

    const context = makeContext(
      {
        ...seedAccountAndTenant(),
        account_api_token: [
          {
            id: "token-read",
            accountId: "user-1",
            name: "Monitor",
            tokenPrefix: raw.slice(0, 12),
            tokenHash: await sha256(raw),
            scopes: ["read"],
            tenantId: null,
            lastUsedAt: null,
            expiresAt: null,
            revokedAt: null,
            createdAt: now,
            updatedAt: now,
          },
        ],
      },
      { email: makeEmailTransport(async () => {}) },
    );

    await expect(
      context.run((auth) =>
        auth.requestEmailChange(bearer(raw), { newEmail: "attacker@example.com" }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    // A write token is still a bearer credential and reaches the handler.
    const writeRaw = "mtx_write_can_mutate";
    context.db.store.account_api_token.push({
      id: "token-write",
      accountId: "user-1",
      name: "Writer",
      tokenPrefix: writeRaw.slice(0, 12),
      tokenHash: await sha256(writeRaw),
      scopes: ["read", "write"],
      tenantId: null,
      lastUsedAt: null,
      expiresAt: null,
      revokedAt: null,
      createdAt: now,
      updatedAt: now,
    });

    await expect(
      context.run((auth) =>
        auth.requestEmailChange(bearer(writeRaw), { newEmail: "next@example.com" }),
      ),
    ).resolves.toMatchObject({ status: "ok" });
  });

  it("refreshes a bearer token's last-used time at most once per window", async () => {
    const now = new Date();
    const recent = new Date(now.getTime() - 60_000);
    const stale = new Date(now.getTime() - 60 * 60_000);

    const context = makeContext({
      ...seedAccountAndTenant(),
      account_api_token: [
        {
          id: "token-recent",
          accountId: "user-1",
          name: "Recent",
          tokenPrefix: "mtx_recent",
          tokenHash: await sha256("mtx_recent_usage"),
          scopes: ["read"],
          tenantId: null,
          lastUsedAt: recent,
          expiresAt: null,
          revokedAt: null,
          createdAt: now,
          updatedAt: now,
        },
        {
          id: "token-stale",
          accountId: "user-1",
          name: "Stale",
          tokenPrefix: "mtx_stale",
          tokenHash: await sha256("mtx_stale_usage"),
          scopes: ["read"],
          tenantId: null,
          lastUsedAt: stale,
          expiresAt: null,
          revokedAt: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    const getBearer = (token: string) =>
      new Request(`${origin}/api/v1/account/api-tokens`, {
        method: "GET",
        headers: { authorization: `Bearer ${token}` },
      });

    await context.run((auth) => auth.listApiTokens(getBearer("mtx_recent_usage")));
    await context.run((auth) => auth.listApiTokens(getBearer("mtx_stale_usage")));

    const byId = new Map(context.db.store.account_api_token.map((row) => [row.id, row]));

    // A dashboard fans out several calls with the same token; a recent use is
    // not rewritten on every one of them.
    expect(byId.get("token-recent")!.lastUsedAt).toEqual(recent);
    // Once the window has passed the usage is recorded.
    expect(byId.get("token-stale")!.lastUsedAt!.getTime()).toBeGreaterThan(stale.getTime());
  });

  it("stops an API token from minting a broader or cross-tenant token", async () => {
    const now = new Date();
    const raw = "mtx_existing_read_token";

    const context = makeContext({
      ...seedAccountAndTenant(),
      account_api_token: [
        {
          id: "token-1",
          accountId: "user-1",
          name: "Existing",
          tokenPrefix: raw.slice(0, 12),
          tokenHash: await sha256(raw),
          scopes: ["read"],
          tenantId: "tenant-1",
          lastUsedAt: null,
          expiresAt: null,
          revokedAt: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    await expect(
      context.run((auth) =>
        auth.createApiToken(bearer(raw), {
          name: "Escalated",
          scopes: ["read", "write"],
          tenantId: "tenant-1",
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    await expect(
      context.run((auth) =>
        auth.createApiToken(bearer(raw), {
          name: "Other tenant",
          scopes: ["read"],
          tenantId: "tenant-2",
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    // Read tokens are monitoring credentials: they cannot mint tokens at all,
    // even at the same scope.
    await expect(
      context.run((auth) =>
        auth.createApiToken(bearer(raw), {
          name: "Same access",
          scopes: ["read"],
          tenantId: "tenant-1",
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);
  });
});

describe("email verification", () => {
  const unverified = () => {
    const seed = seedAccountAndTenant();
    seed.account = [{ ...seed.account[0], emailVerified: false }];

    return seed;
  };

  it("uses deployment branding for verification email", async () => {
    const sent: Array<{ text: string; html?: string }> = [];
    const { run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
      onboardingBranding: {
        brandName: "Acme Device Management",
        brandColor: "#16a34a",
        logoUrl: "/assets/acme.png",
      },
    });

    await run((auth) => auth.requestEmailVerification(session()));

    expect(sent[0].html).toContain("Acme Device Management</td>");
    expect(sent[0].html).toContain('src="https://enterprise.test/assets/acme.png"');
    expect(sent[0].html).toContain("background:#16a34a;");
    expect(sent[0].html).toContain("color:#1c1917;");
  });

  it("verifies a six-digit code and consumes it", async () => {
    const sent: Array<{
      text: string;
      html?: string;
      headers?: Readonly<Record<string, string>>;
    }> = [];

    const { db, run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
    });

    const requested = await run((auth) => auth.requestEmailVerification(session()));
    const code = sent[0].text.match(/code is:?\s+(\d{6})/)?.[1];
    expect(code).toMatch(/^\d{6}$/);
    // The code is also a header for mail-client autofill.
    expect(sent[0].headers).toEqual({ "OTP-Token": code });
    expect(requested.challenge).toEqual(expect.stringMatching(SIGNED_TOKEN));
    expect(sent[0].html).toContain('role="presentation"');
    expect(sent[0].html).toContain("email-code");
    expect(sent[0].html).toContain(code!);
    expect(sent[0].html).toContain('name="color-scheme"');

    const result = await run((auth) =>
      auth.verifyEmail(session(), { code, challenge: requested.challenge }),
    );

    expect(result).toEqual({ status: "ok" });
    expect(db.store.account[0]!.emailVerified).toBe(true);
  });

  it.each([
    ["legacy", null],
    ["IdP-verified", "idp"],
  ])("lets a %s account reverify and stamps Mattrax proof", async (_label, marker) => {
    const sent: Array<{ text: string }> = [];
    const seed = seedAccountAndTenant();
    seed.account = [
      {
        ...seed.account[0],
        emailVerified: true,
        emailVerifiedBy: marker as "mattrax" | "idp" | null,
      },
    ];

    const { db, run } = makeContext(seed, {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
    });

    const requested = await run((auth) => auth.requestEmailVerification(session()));
    const code = sent[0]?.text.match(/code is:?\s+(\d{6})/)?.[1];

    expect(code).toMatch(/^\d{6}$/);

    await run((auth) => auth.verifyEmail(session(), { code, challenge: requested.challenge }));

    expect(db.store.account[0]).toMatchObject({
      emailVerified: true,
      emailVerifiedBy: "mattrax",
    });
  });

  it("tries the provider in the request and keeps a failed code queued", async () => {
    const sent: Array<unknown> = [];

    const { db, run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => {
        sent.push(message);

        throw new Error("provider down");
      }),
    });

    const requested = await run((auth) => auth.requestEmailVerification(session()));

    // A code cannot wait for the sweep, so the request attempts the row once...
    expect(sent).toHaveLength(1);
    // ...and the row survives the failure for the cron to retry, which is what
    // lets the page tell the person the mail did not go out.
    expect(requested.challenge).toEqual(expect.stringMatching(SIGNED_TOKEN));
    expect(requested.emailSent).toBe(false);
    expect(db.store.email_outbox).toHaveLength(1);
    expect(db.store.email_outbox[0]).toMatchObject({
      recipient: "owner@example.com",
      template: "email_verification",
      subjectAccountId: "user-1",
      status: "pending",
      attempts: 1,
    });
  });

  it("reports a delivered verification code as sent", async () => {
    const sent: Array<unknown> = [];

    const { db, run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => void sent.push(message)),
    });

    const requested = await run((auth) => auth.requestEmailVerification(session()));

    // The address is waiting on this code, so it leaves in the request.
    expect(sent).toHaveLength(1);
    expect(requested.emailSent).toBe(true);
    expect(db.store.email_outbox[0]).toMatchObject({
      template: "email_verification",
      status: "sent",
      attempts: 1,
    });
  });

  it("refuses to claim a verification code was sent without a mailer", async () => {
    const { db, run } = makeContext(unverified());

    await expect(run((auth) => auth.requestEmailVerification(session()))).rejects.toBeInstanceOf(
      EnterpriseNotConfigured,
    );
    expect(db.store.account[0]!.emailVerified).toBe(false);
  });

  it("sends one welcome email after code verification", async () => {
    const sent: Array<{
      to: string;
      from: { name: string; email: string };
      replyTo?: string;
      subject: string;
      text: string;
    }> = [];

    const { db, run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
    });

    const requested = await run((auth) => auth.requestEmailVerification(session()));
    const code = sent[0].text.match(/code is:?\s+(\d{6})/)?.[1];
    expect(code).toMatch(/^\d{6}$/);

    await run((auth) => auth.verifyEmail(session(), { code, challenge: requested.challenge }));

    const welcome = sent.filter((message) => message.subject === "Welcome to Mattrax");
    expect(welcome).toHaveLength(1);
    expect(welcome[0]).toMatchObject({
      to: "owner@example.com",
      from: { name: "Oscar from Mattrax", email: "hello@mattrax.cloud" },
      replyTo: "oscar@otbeaumont.me",
    });
    expect(welcome[0].text).toContain("Hey Owner,");
    expect(db.store.account[0]!.welcomeEmailSentAt).toBeInstanceOf(Date);

    // A retried verification (or a duplicate hook) must not send again.
    await run((auth) => auth.verifyEmail(session(), { code, challenge: requested.challenge }));

    expect(sent.filter((message) => message.subject === "Welcome to Mattrax")).toHaveLength(1);
  });

  it("sends one welcome email after link verification", async () => {
    const sent: Array<{ to: string; subject: string; text: string }> = [];

    const { run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
    });

    await run((auth) => auth.requestEmailVerification(session()));
    const token = sent[0].text.match(/verify-email\?token=([^\s]+)/)?.[1];
    expect(token).toBeTruthy();

    await run((auth) => auth.verifyEmail(session(), { token: decodeURIComponent(token!) }));
    await run((auth) => auth.verifyEmail(session(), { token: decodeURIComponent(token!) }));

    expect(sent.filter((message) => message.subject === "Welcome to Mattrax")).toHaveLength(1);
  });

  it("rejects a wrong code and counts the attempt", async () => {
    const sent: Array<{ text: string }> = [];

    const { db, run } = makeContext(unverified(), {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
    });

    const requested = await run((auth) => auth.requestEmailVerification(session()));
    const code = sent[0].text.match(/code is:?\s+(\d{6})/)?.[1];
    const wrong = String(Number(code) === 0 ? 1 : 0).padStart(6, "0");
    await expect(
      run((auth) => auth.verifyEmail(session(), { code: wrong, challenge: requested.challenge })),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
    expect(db.store.account[0]!.emailVerified).toBe(false);
  });

  it("requires the current email to be verified before changing it", async () => {
    const { run } = makeContext(unverified());
    const grant = await grantFor("email-change");

    await expect(
      run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" })),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("will not issue API tokens to an unverified account", async () => {
    const { run } = makeContext(unverified());
    const grant = await grantFor("api-token-create");
    await expect(
      run((auth) => auth.createApiToken(session(grant), { name: "CLI" })),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);
  });
});

describe("email change ceremony", () => {
  const sent: Array<{ to: string; subject: string; text: string; html?: string }> = [];

  const makeEmailContext = (initial = seedAccountAndTenant()) => {
    sent.length = 0;

    return makeContext(initial, {
      email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
    });
  };

  /** The confirmation and cancellation links the two emails carried. */
  const linksFrom = () => {
    const confirm = sent.find((message) => message.to.startsWith("new@"))?.text;
    const cancel = sent.find((message) => message.text.includes("emailCancelToken"))?.text;

    return {
      confirm: decodeURIComponent(confirm?.match(/emailToken=([^\s]+)/)?.[1] ?? ""),
      cancel: decodeURIComponent(cancel?.match(/emailCancelToken=([^\s]+)/)?.[1] ?? ""),
    };
  };

  const recoveryDeps = (db: ReturnType<typeof makeDb>) => ({
    db,
    authSecret,
    origin,
    email: makeEmailTransport(async (message: any) => void sent.push(message), { local: true }),
  });

  const recoveryProofFromSent = () => {
    const message = sent.find((item) => item.subject === "Recover access to your Mattrax account");

    return decodeURIComponent(message?.text.match(/recover\?token=([^\s]+)/)?.[1] ?? "");
  };

  it("requires a step-up grant before it will start a change", async () => {
    const { run } = makeEmailContext();

    await expect(
      run((auth) => auth.requestEmailChange(session(), { newEmail: "new@example.com" })),
    ).rejects.toBeInstanceOf(StepUpRequired);
    expect(sent).toHaveLength(0);
  });

  it("rejects an invalid new address with a typed bad request", async () => {
    const { db, run } = makeEmailContext();
    const grant = await grantFor("email-change");

    await expect(
      run((auth) => auth.requestEmailChange(session(grant), { newEmail: "nonsense" })),
    ).rejects.toMatchObject({ _tag: "EnterpriseBadRequest" });
    expect(db.store.account_email_change).toHaveLength(0);
    expect(sent).toHaveLength(0);
  });

  it("refuses an email change when the deployment cannot send email", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());
    const grant = await grantFor("email-change");

    await expect(
      run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" })),
    ).rejects.toBeInstanceOf(EnterpriseNotConfigured);
    expect(db.store.account_email_change).toHaveLength(0);
  });

  it("notifies the new address and the old address with a cancel link", async () => {
    const { db, run } = makeEmailContext();
    const grant = await grantFor("email-change");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));

    expect(sent).toHaveLength(2);
    expect(sent.map((message) => message.to).sort()).toEqual([
      "new@example.com",
      "owner@example.com",
    ]);
    expect(sent.find((message) => message.to === "owner@example.com")?.subject).toBe(
      "Your Mattrax email address is being changed",
    );
    expect(linksFrom().confirm).toEqual(expect.stringMatching(RANDOM_TOKEN));
    expect(linksFrom().cancel).toEqual(expect.stringMatching(RANDOM_TOKEN));
    expect(db.store.account_email_change).toHaveLength(1);
    expect(db.store.account_audit_log.map((row: any) => row.action)).toContain(
      "account.email_change_requested",
    );

    expect(sent.every((message) => message.html?.includes('role="presentation"'))).toBe(true);
    expect(sent.every((message) => message.html?.includes('name="color-scheme"'))).toBe(true);
  });

  it("escapes the requested address in the branded notices", async () => {
    const { run } = makeEmailContext();
    const grant = await grantFor("email-change");
    const newEmail = "a&b@example.com";

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail }));

    const confirmation = sent.find((message) => message.to === newEmail);
    const notice = sent.find((message) => message.to === "owner@example.com");

    expect(confirmation?.html).toContain('role="presentation"');
    expect(notice?.html).toContain("a&amp;b@example.com");
    expect(notice?.html).not.toContain("a&b@example.com");
  });

  it("bumps the security revision and consumes the token once", async () => {
    const { db, run } = makeEmailContext();
    const grant = await grantFor("email-change");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));

    const { confirm } = linksFrom();
    const revisionBefore = db.store.account[0]!.authRevision;
    expect(revisionBefore).toBeUndefined();

    await expect(run((auth) => auth.verifyEmailChange({ token: confirm }))).resolves.toEqual({
      status: "ok",
    });

    expect(db.store.account[0]).toMatchObject({
      email: "new@example.com",
      emailVerified: true,
    });
    expect(db.store.account[0]!.authRevision).toMatch(/^rv_[a-f0-9]{24}$/);
    expect(db.store.account_email_change[0]!.consumedAt).toBeInstanceOf(Date);
    expect(db.store.account_audit_log.map((row: any) => row.action)).toContain(
      "account.email_change_completed",
    );

    await expect(run((auth) => auth.verifyEmailChange({ token: confirm }))).rejects.toBeInstanceOf(
      EnterpriseBadRequest,
    );
    expect(db.store.account[0]!.email).toBe("new@example.com");
  });

  it("cancels a pending recovery proof when the email changes", async () => {
    const { db, run } = makeEmailContext();
    const deps = recoveryDeps(db);
    const grant = await grantFor("email-change");

    await runEffect(requestAccountRecovery(deps, { email: "owner@example.com" }));
    const proof = recoveryProofFromSent();
    expect(proof).not.toBe("");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));
    await run((auth) => auth.verifyEmailChange({ token: linksFrom().confirm }));

    expect(db.store.account[0]!.email).toBe("new@example.com");
    expect(db.store.account_recovery[0]).toMatchObject({
      status: "cancelled",
      cancelledAt: expect.any(Date),
    });
    await expect(
      runEffect(verifyAccountRecoveryProof(deps, { token: proof })),
    ).rejects.toBeInstanceOf(RecoveryRejected);
  });

  it("cancels an already-issued recovery completion token when the email changes", async () => {
    const { db, run } = makeEmailContext();
    const deps = recoveryDeps(db);
    const grant = await grantFor("email-change");

    await runEffect(requestAccountRecovery(deps, { email: "owner@example.com" }));
    const verified = await runEffect(
      verifyAccountRecoveryProof(deps, { token: recoveryProofFromSent() }),
    );

    if (verified.status !== "ready") throw new Error("expected a completion token");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));
    await run((auth) => auth.verifyEmailChange({ token: linksFrom().confirm }));
    const revisionAfterEmailChange = db.store.account[0]!.authRevision;

    expect(db.store.account_recovery[0]).toMatchObject({
      status: "cancelled",
      cancelledAt: expect.any(Date),
    });
    await expect(runEffect(redeemRecoveryToken(db, verified.signInToken))).resolves.toBeUndefined();
    expect(db.store.account[0]!.authRevision).toBe(revisionAfterEmailChange);
  });

  it("cannot leave a usable proof when proof verification races email rotation", async () => {
    const { db, run } = makeEmailContext();
    const deps = recoveryDeps(db);
    const grant = await grantFor("email-change");

    await runEffect(requestAccountRecovery(deps, { email: "owner@example.com" }));
    const proof = recoveryProofFromSent();
    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));
    const confirm = linksFrom().confirm;

    const [change, verification] = await Promise.all([
      run((auth) => Effect.exit(auth.verifyEmailChange({ token: confirm }))),
      runEffect(Effect.exit(verifyAccountRecoveryProof(deps, { token: proof }))),
    ]);

    expect(Exit.isSuccess(change)).toBe(true);
    expect(db.store.account[0]!.email).toBe("new@example.com");
    expect(db.store.account_recovery[0]!.status).toBe("cancelled");

    if (Exit.isSuccess(verification) && verification.value.status === "ready")
      await expect(
        runEffect(redeemRecoveryToken(db, verification.value.signInToken)),
      ).resolves.toBeUndefined();
  });

  it("rejects a completion that read the old email before a concurrent rotation committed", async () => {
    const { db, run } = makeEmailContext();
    const deps = recoveryDeps(db);
    const grant = await grantFor("email-change");

    await runEffect(requestAccountRecovery(deps, { email: "owner@example.com" }));
    const verified = await runEffect(
      verifyAccountRecoveryProof(deps, { token: recoveryProofFromSent() }),
    );

    if (verified.status !== "ready") throw new Error("expected a completion token");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));
    const confirm = linksFrom().confirm;
    const originalTransaction = db.transaction;
    let transactions = 0;
    let entered!: () => void;
    let release!: () => void;
    const firstTransaction = new Promise<void>((resolve) => {
      entered = resolve;
    });
    const resume = new Promise<void>((resolve) => {
      release = resolve;
    });

    db.transaction = ((work: any) => {
      transactions += 1;

      if (transactions !== 1) return originalTransaction(work);

      return Effect.gen(function* () {
        entered();
        yield* Effect.promise(() => resume);

        return yield* originalTransaction(work);
      });
    }) as typeof db.transaction;

    try {
      const redemption = runEffect(redeemRecoveryToken(db, verified.signInToken));
      await firstTransaction;
      await run((auth) => auth.verifyEmailChange({ token: confirm }));
      release();

      await expect(redemption).resolves.toBeUndefined();
    } finally {
      release();
      db.transaction = originalTransaction;
    }

    expect(db.store.account[0]!.email).toBe("new@example.com");
    expect(db.store.account_recovery[0]!.status).toBe("cancelled");
  });

  it("rolls back email rotation when recovery cancellation fails", async () => {
    const { db, run } = makeEmailContext();
    const deps = recoveryDeps(db);
    const grant = await grantFor("email-change");

    await runEffect(requestAccountRecovery(deps, { email: "owner@example.com" }));
    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));
    const originalUpdate = db.update;
    db.update = ((table: any) => {
      if (table !== schema.accountRecovery) return originalUpdate(table);

      return {
        set: () => ({
          where: () => Effect.fail(new Error("recovery cancellation unavailable")),
        }),
      };
    }) as typeof db.update;

    try {
      await expect(
        run((auth) => auth.verifyEmailChange({ token: linksFrom().confirm })),
      ).rejects.toThrow("recovery cancellation unavailable");
    } finally {
      db.update = originalUpdate;
    }

    expect(db.store.account[0]!.email).toBe("owner@example.com");
    expect(db.store.account_email_change[0]!.consumedAt).toBeNull();
    expect(db.store.account_recovery[0]!.status).toBe("pending_proof");
  });
  it("returns a conflict when the address is registered during the hour", async () => {
    const { db, run } = makeEmailContext();
    const grant = await grantFor("email-change");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));

    // Someone else registers the target address after the request was made.
    const now = new Date();

    db.store.account.push({
      id: "user-2",
      name: "Other",
      email: "new@example.com",
      emailVerified: true,
      disabled: false,
      source: "manual",
      totpEnabled: false,
      passkeyEnabled: true,
      authRevision: "revision-other",
      welcomeEmailSentAt: null,
      createdAt: now,
      updatedAt: now,
    });

    const { confirm } = linksFrom();

    await expect(run((auth) => auth.verifyEmailChange({ token: confirm }))).rejects.toBeInstanceOf(
      EnterpriseConflict,
    );
    expect(db.store.account[0]!.email).toBe("owner@example.com");
  });

  it("cancels from the old address's link and records it", async () => {
    const { db, run } = makeEmailContext();
    const grant = await grantFor("email-change");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "new@example.com" }));

    const { confirm, cancel } = linksFrom();

    await expect(run((auth) => auth.cancelEmailChange({ token: cancel }))).resolves.toEqual({
      status: "ok",
    });
    expect(db.store.account_email_change[0]!.cancelledAt).toBeInstanceOf(Date);
    expect(db.store.account_audit_log.map((row: any) => row.action)).toContain(
      "account.email_change_cancelled",
    );

    // The confirmation link no longer applies.
    await expect(run((auth) => auth.verifyEmailChange({ token: confirm }))).rejects.toBeInstanceOf(
      EnterpriseBadRequest,
    );
    expect(db.store.account[0]!.email).toBe("owner@example.com");
  });

  it("supersedes an unanswered request when a new one starts", async () => {
    const { db, run } = makeEmailContext();
    const grant = await grantFor("email-change");

    await run((auth) => auth.requestEmailChange(session(grant), { newEmail: "first@example.com" }));
    const first = linksFrom().confirm;

    await run((auth) =>
      auth.requestEmailChange(session(grant), { newEmail: "second@example.com" }),
    );

    expect(db.store.account_email_change).toHaveLength(2);
    await expect(run((auth) => auth.verifyEmailChange({ token: first }))).rejects.toBeInstanceOf(
      EnterpriseBadRequest,
    );
  });
});

describe("account recovery completion", () => {
  const completionToken = "completion-token-under-test";

  const seedCompletion = async () => {
    const now = new Date();

    return {
      account: [
        {
          id: "user-1",
          name: "Owner",
          email: "owner@example.com",
          emailVerified: true,
          disabled: false,
          source: "manual",
          totpEnabled: false,
          passkeyEnabled: false,
          authRevision: "revision-before-recovery",
          welcomeEmailSentAt: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      account_recovery: [
        {
          id: "recovery-1",
          accountId: "user-1",
          email: "owner@example.com",
          status: "ready",
          approvalRequired: false,
          approvalOrganizationId: null,
          proofTokenHash: "proof-hash",
          approvalTokenHash: null,
          completionTokenHash: await sha256(completionToken),
          approvedByAccountId: null,
          approvedAt: null,
          completedAt: null,
          cancelledAt: null,
          expiresAt: new Date(now.getTime() + 15 * 60_000),
          createdAt: now,
          updatedAt: now,
        },
      ],
    };
  };

  it("rolls back token consumption and the revision bump when the audit cannot be written", async () => {
    const db = makeDb(await seedCompletion());
    const originalInsert = db.insert;
    db.insert = ((table: any) => {
      if (table !== schema.accountAuditLog) return originalInsert(table);

      return { values: () => Effect.fail(new Error("account audit unavailable")) };
    }) as typeof db.insert;

    try {
      await expect(runEffect(redeemRecoveryToken(db, completionToken))).rejects.toThrow(
        "account audit unavailable",
      );
    } finally {
      db.insert = originalInsert;
    }

    // A completion that cannot be recorded must not happen at all: the link is
    // still live and existing sessions were not invalidated for nothing.
    expect(db.store.account_recovery[0]).toMatchObject({ status: "ready", completedAt: null });
    expect(db.store.account[0]!.authRevision).toBe("revision-before-recovery");
    expect(db.store.account_audit_log).toHaveLength(0);

    // Once the audit store recovers the same link completes normally.
    await expect(runEffect(redeemRecoveryToken(db, completionToken))).resolves.toEqual({
      accountId: "user-1",
    });
    expect(db.store.account_recovery[0]).toMatchObject({
      status: "completed",
      completedAt: expect.any(Date),
    });
    expect(db.store.account[0]!.authRevision).not.toBe("revision-before-recovery");
    expect(db.store.account_audit_log).toMatchObject([
      { action: "account.recovery_completed", targetId: "recovery-1" },
    ]);
  });
});

describe("account audit stream", () => {
  it("records the first authenticated use of a session with its client descriptor", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());

    const request = new Request(`${origin}/api/v1/me`, {
      headers: {
        cookie: "__Host-mattrax_session=test",
        "user-agent":
          "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Safari/537.36",
        "x-mattrax-client-address": "203.0.113.9",
      },
    });

    await run((auth) => auth.requireUser(request));

    expect(db.store.account_session_context).toHaveLength(1);
    expect(db.store.account_session_context[0]).toMatchObject({
      sessionId: "session-1",
      accountId: "user-1",
      browser: "Chrome",
      platform: "macOS",
      deviceType: "desktop",
    });
    // The raw address is never stored; the digest is a bounded prefix.
    expect(db.store.account_session_context[0]!.ipHash).toMatch(/^[a-f0-9]{32}$/);
    expect(JSON.stringify(db.store.account_session_context)).not.toContain("203.0.113.9");

    expect(db.store.account_audit_log).toMatchObject([
      { action: "account.sign_in", targetType: "session", targetId: "session-1" },
    ]);

    // A second request refreshes nothing and does not duplicate the sign-in.
    await run((auth) => auth.requireUser(request));
    expect(db.store.account_audit_log).toHaveLength(1);
  });

  it("records a failed step-up without revealing the factor to the client", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());

    await expect(
      run((auth) => auth.stepUpTotp(session(), { code: "000000", action: "api-token-create" })),
    ).rejects.toBeInstanceOf(StepUpRequired);

    expect(
      db.store.account_audit_log.filter((row: any) => row.action === "account.step_up_failed"),
    ).toMatchObject([
      {
        action: "account.step_up_failed",
        targetType: "step_up",
        targetId: "api-token-create",
      },
    ]);
  });

  it("records API token creation and revocation", async () => {
    const { db, run } = makeContext(seedAccountAndTenant());
    const createGrant = await grantFor("api-token-create");

    const created = await run((auth) =>
      auth.createApiToken(session(createGrant), { name: "CLI", scopes: ["read"] }),
    );

    const revokeGrant = await grantFor("api-token-revoke");

    await run((auth) => auth.revokeApiToken(session(revokeGrant), created.item.id));

    expect(
      db.store.account_audit_log
        .map((row: any) => row.action)
        .filter((action: string) => action.startsWith("account.api_token")),
    ).toEqual(["account.api_token_created", "account.api_token_revoked"]);
  });

  it("records OAuth connection revocation with the client and permission names", async () => {
    const initial = seedAccountAndTenant();
    const now = new Date();
    initial.account_api_token = [];
    const { db, run } = makeContext({
      ...initial,
      mcp_oauth_client: [
        {
          id: "client-1",
          name: "Fleet assistant",
          redirectUris: ["https://client.example/callback"],
          createdAt: now,
          lastUsedAt: null,
        },
      ],
      mcp_oauth_connection: [
        {
          id: "connection-1",
          accountId: "user-1",
          clientId: "client-1",
          scopes: ["devices.read"],
          requestCount: 0,
          lastUsedAt: null,
          lastAction: null,
          revokedAt: null,
          createdAt: now,
        },
      ],
      mcp_oauth_token: [{ id: "token-1", connectionId: "connection-1", revokedAt: null }],
      mcp_oauth_code: [{ id: "code-1", connectionId: "connection-1", consumedAt: null }],
    });

    await run((auth) => auth.requireUser(session()));
    const request = new Request(`${origin}/api/v1/account/mcp-connections/connection-1`, {
      method: "DELETE",
      headers: {
        cookie: "__Host-mattrax_session=test",
        origin,
        "x-effect-auth-csrf": "1",
      },
    });

    await expect(run((auth) => auth.revokeMcpConnection(request, "connection-1"))).resolves.toEqual(
      {
        status: "ok",
      },
    );

    expect(db.store.mcp_oauth_connection[0]!.revokedAt).toBeInstanceOf(Date);
    expect(db.store.mcp_oauth_token[0]!.revokedAt).toBeInstanceOf(Date);
    expect(db.store.mcp_oauth_code[0]!.consumedAt).toBeInstanceOf(Date);
    expect(
      db.store.account_audit_log.find((row: any) => row.action === "account.mcp_oauth_revoked"),
    ).toMatchObject({
      subjectAccountId: "user-1",
      actorAccountId: "user-1",
      targetType: "mcp_oauth_connection",
      targetId: "connection-1",
      metadata: {
        clientId: "client-1",
        clientName: "Fleet assistant",
        scopes: ["devices.read"],
        permissions: ["View devices"],
      },
    });
    const audit = JSON.stringify(db.store.account_audit_log);
    expect(audit).not.toContain("token-1");
    expect(audit).not.toContain("code-1");
  });

  it("rolls back OAuth revocation when its account audit cannot be written", async () => {
    const initial = seedAccountAndTenant();
    const now = new Date();
    const { db, run } = makeContext({
      ...initial,
      mcp_oauth_client: [
        {
          id: "client-1",
          name: "Fleet assistant",
          redirectUris: ["https://client.example/callback"],
          createdAt: now,
          lastUsedAt: null,
        },
      ],
      mcp_oauth_connection: [
        {
          id: "connection-1",
          accountId: "user-1",
          clientId: "client-1",
          scopes: ["devices.read"],
          requestCount: 0,
          lastUsedAt: null,
          lastAction: null,
          revokedAt: null,
          createdAt: now,
        },
      ],
      mcp_oauth_token: [{ id: "token-1", connectionId: "connection-1", revokedAt: null }],
      mcp_oauth_code: [{ id: "code-1", connectionId: "connection-1", consumedAt: null }],
    });

    await run((auth) => auth.requireUser(session()));
    const originalInsert = db.insert;
    db.insert = ((table: any) => {
      if (table !== schema.accountAuditLog) return originalInsert(table);

      return { values: () => Effect.fail(new Error("account audit unavailable")) };
    }) as typeof db.insert;
    const request = new Request(`${origin}/api/v1/account/mcp-connections/connection-1`, {
      method: "DELETE",
      headers: {
        cookie: "__Host-mattrax_session=test",
        origin,
        "x-effect-auth-csrf": "1",
      },
    });

    try {
      await expect(
        run((auth) => auth.revokeMcpConnection(request, "connection-1")),
      ).rejects.toThrow("account audit unavailable");
    } finally {
      db.insert = originalInsert;
    }

    expect(db.store.mcp_oauth_connection[0]!.revokedAt).toBeNull();
    expect(db.store.mcp_oauth_token[0]!.revokedAt).toBeNull();
    expect(db.store.mcp_oauth_code[0]!.consumedAt).toBeNull();
    expect(
      db.store.account_audit_log.some((row: any) => row.action === "account.mcp_oauth_revoked"),
    ).toBe(false);
  });
});
