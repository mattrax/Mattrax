import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { EnterpriseUnauthorized } from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const origin = "https://enterprise.test";
const authSecret = "enrollment-access-test-secret";
const now = new Date("2026-11-11T10:00:00.000Z");
const headers = { cookie: "mattrax_session=member" };
const outsiderHeaders = { cookie: "mattrax_session=outsider" };

const makeContext = () => {
  const db = makeDb();
  db.store.account.push(
    {
      id: "user-1",
      name: "Owner",
      email: "owner@example.com",
      emailVerified: true,
      image: null,
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "user-2",
      name: "Outsider",
      email: "outsider@example.com",
      emailVerified: true,
      image: null,
      createdAt: now,
      updatedAt: now,
    },
  );
  db.store.organization.push({
    id: "org-1",
    name: "Acme",
    slug: "acme",
    logo: null,
    displayName: null,
    supportEmail: "support@example.com",
    brandColor: null,
    metadata: null,
    stripeCustomerId: null,
    createdAt: now,
    updatedAt: now,
  });
  db.store.member.push({
    id: "member-1",
    organizationId: "org-1",
    accountId: "user-1",
    role: "owner",
    createdAt: now,
    updatedAt: now,
  });

  const session = (subjectId: string, proofs = 1) => ({
    sessionId: "session-1",
    subjectId,
    assurance: {
      method: "passkey",
      factors: ["possession"],
      evidence: Array.from({ length: proofs }, () => ({
        factors: ["possession"],
        userVerified: true,
        phishingResistant: true,
      })),
    },
  });

  const auth = {
    requireUser: (input: any) => {
      const requestHeaders =
        input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      if (requestHeaders.cookie === headers.cookie)
        return Effect.succeed({ user: db.store.account[0], session: session("user-1") });

      if (requestHeaders.cookie === outsiderHeaders.cookie)
        return Effect.succeed({ user: db.store.account[1], session: session("user-2") });

      if (requestHeaders.cookie === "mattrax_session=api-token")
        return Effect.succeed({
          user: db.store.account[0],
          apiToken: { id: "token-1", accountId: "user-1" },
        });

      if (requestHeaders.cookie === "mattrax_session=mfa-one")
        return Effect.succeed({
          user: { ...db.store.account[0], totpEnabled: true },
          session: session("user-1", 1),
        });

      if (requestHeaders.cookie === "mattrax_session=mfa-two")
        return Effect.succeed({
          user: { ...db.store.account[0], totpEnabled: true },
          session: session("user-1", 2),
        });

      if (requestHeaders.cookie === "mattrax_session=oauth")
        return Effect.succeed({
          user: db.store.account[0],
          oauth: { accountId: "user-1", connectionId: "connection-1" },
        });

      if (requestHeaders.cookie === "mattrax_session=no-assurance")
        return Effect.succeed({
          user: db.store.account[0],
          session: { sessionId: "session-1", subjectId: "user-1" },
        });

      return Effect.fail(new EnterpriseUnauthorized({ message: "Unauthenticated" }));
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
      // SAFETY: these tests never reach R2.
      r2: makeTestR2(),
      // SAFETY: the fake implements only the auth methods this flow calls.
      auth: auth as any,
      authSecret,
    }),
  );

  return { db, service };
};

type Service = ReturnType<typeof createEnterpriseService>;

const enrollmentId = async (service: Service) => {
  const enrollment = await runEffect(service.getTenantEnrollment(request(headers), "org-1"));

  return enrollment.id;
};

const patchAccess = (
  service: Service,
  payload: {
    enrollmentAccess?: "open" | "account" | "directory";
    directoryEnrollmentEnabled?: boolean;
    code?: string | null;
  },
) => runEffect(service.patchTenantEnrollment(request(headers), "org-1", payload));

const lookup = (
  service: Service,
  id: string,
  options: { code?: string; headers?: Readonly<Record<string, string>> } = {},
) =>
  runEffect(
    service.getEnrollment(id, options.code, {
      platform: "apple",
      ip: "203.0.113.9",
      userAgent: "vitest",
      headers: options.headers,
    }),
  );

const attempts = (db: ReturnType<typeof makeDb>) => db.store.enrollment_attempt;

describe("enrollment access policy", () => {
  it("requires a signed-in account by default", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);

    const enrollment = await lookup(service, id);

    expect(enrollment).toMatchObject({ authenticated: false, accessRequired: "account" });
    await expect(lookup(service, id, { headers })).resolves.toMatchObject({
      authenticated: true,
    });

    // The submitted password (and any other query state) must not travel
    // through the identity provider round trip.
    await expect(lookup(service, id, { code: "shared-code" })).resolves.toMatchObject({
      accessDeniedReason: "not_signed_in",
      signInUrl: `/login?returnTo=${encodeURIComponent(`/enroll/${id}`)}`,
    });
  });

  it("keeps open self-service as an explicit opt-in", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "open" });

    const enrollment = await lookup(service, id);

    expect(enrollment).toMatchObject({ authenticated: true });
    expect("accessRequired" in enrollment).toBe(false);
  });

  it("requires a member account when access is account", async () => {
    const { db, service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account" });

    const anonymous = await lookup(service, id);

    expect(anonymous).toMatchObject({
      authenticated: false,
      accessRequired: "account",
      accessDeniedReason: "not_signed_in",
      signInUrl: "/login?returnTo=%2Fenroll%2F" + encodeURIComponent(id),
    });
    expect(anonymous).not.toHaveProperty("apple");
    expect(attempts(db)[0]).toMatchObject({
      outcome: "unauthorized",
      detail: "Enrollment requires a signed-in Mattrax account",
    });
  });

  it("denies an account that is not a member of the tenant", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account" });

    const denied = await lookup(service, id, { headers: outsiderHeaders });

    expect(denied).toMatchObject({
      authenticated: false,
      accessRequired: "account",
      accessDeniedReason: "not_member",
    });
  });

  it("allows a signed-in member", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account" });

    const allowed = await lookup(service, id, { headers });

    expect(allowed).toMatchObject({ authenticated: true });
    expect("accessRequired" in allowed).toBe(false);
  });

  it("rejects an API token and an MFA-incomplete session", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account" });

    await expect(
      lookup(service, id, {
        headers: { cookie: "mattrax_session=api-token", authorization: "Bearer token" },
      }),
    ).resolves.toMatchObject({ authenticated: false, accessRequired: "account" });

    await expect(
      lookup(service, id, { headers: { cookie: "mattrax_session=mfa-one" } }),
    ).resolves.toMatchObject({
      authenticated: false,
      accessRequired: "account",
      accessDeniedReason: "insufficient_assurance",
    });

    await expect(
      lookup(service, id, { headers: { cookie: "mattrax_session=mfa-two" } }),
    ).resolves.toMatchObject({ authenticated: true });
  });

  it("rejects OAuth and sessions without assurance evidence", async () => {
    const { db, service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account" });

    await expect(
      lookup(service, id, { headers: { cookie: "mattrax_session=oauth" } }),
    ).resolves.toMatchObject({ authenticated: false, accessDeniedReason: "not_signed_in" });

    await expect(
      lookup(service, id, { headers: { cookie: "mattrax_session=no-assurance" } }),
    ).resolves.toMatchObject({
      authenticated: false,
      accessDeniedReason: "insufficient_assurance",
    });

    expect(attempts(db).some((row) => row.outcome === "reauth_required")).toBe(true);
  });

  it("still requires the password after the account check", async () => {
    const { db, service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account", code: "correct-code" });

    const wrong = await lookup(service, id, { headers, code: "wrong-code" });

    expect(wrong).toMatchObject({ authenticated: false });
    expect("accessRequired" in wrong).toBe(false);
    expect(attempts(db).some((row) => row.outcome === "bad_code")).toBe(true);
    expect((await lookup(service, id, { headers, code: "correct-code" })).authenticated).toBe(true);
  });

  it("requires a directory-linked account when access is directory", async () => {
    const { db, service } = makeContext();
    const id = await enrollmentId(service);
    db.store.sso_config.push({
      organizationId: "org-1",
      enabled: true,
      azureTenantId: "entra-tenant",
      autoProvision: true,
      requireMfa: false,
      createdAt: now,
      updatedAt: now,
    });
    await patchAccess(service, { enrollmentAccess: "directory" });

    // The settings page reads this from the enrollment response rather than a
    // separate identity query, so a role without identity.read still works.
    await expect(
      runEffect(service.getTenantEnrollment(request(headers), "org-1")),
    ).resolves.toMatchObject({ directoryProviderConfigured: true });

    // A member who signed in with a password is not a directory identity.
    const memberOnly = await lookup(service, id, { headers });

    expect(memberOnly).toMatchObject({
      authenticated: false,
      accessRequired: "directory",
      accessDeniedReason: "directory_link_required",
    });

    // A link belonging to a different tenant must not satisfy this one.
    db.store.sso_identity.push({
      organizationId: "org-2",
      objectId: "other-object",
      accountId: "user-1",
      createdAt: now,
    });
    await expect(lookup(service, id, { headers })).resolves.toMatchObject({
      authenticated: false,
      accessDeniedReason: "directory_link_required",
    });

    db.store.sso_identity.push({
      organizationId: "org-1",
      objectId: "entra-object-1",
      accountId: "user-1",
      createdAt: now,
    });

    await expect(lookup(service, id, { headers })).resolves.toMatchObject({ authenticated: true });
  });

  it("falls back to requiring an account when directory sign-in is disabled", async () => {
    const { db, service } = makeContext();
    const id = await enrollmentId(service);
    db.store.sso_config.push({
      organizationId: "org-1",
      enabled: true,
      azureTenantId: "entra-tenant",
      autoProvision: true,
      requireMfa: false,
      createdAt: now,
      updatedAt: now,
    });
    await patchAccess(service, {
      enrollmentAccess: "directory",
      directoryEnrollmentEnabled: false,
    });

    const anonymous = await lookup(service, id);

    expect(anonymous).toMatchObject({ authenticated: false, accessRequired: "account" });
    await expect(lookup(service, id, { headers })).resolves.toMatchObject({ authenticated: true });
  });

  it("falls back to an account when no directory provider is configured", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "directory" });

    const anonymous = await lookup(service, id);

    expect(anonymous).toMatchObject({ authenticated: false, accessRequired: "account" });
    await expect(lookup(service, id, { headers })).resolves.toMatchObject({ authenticated: true });
  });

  it("gates the enrollment answers form under the same policy", async () => {
    const { service } = makeContext();
    const id = await enrollmentId(service);
    await patchAccess(service, { enrollmentAccess: "account" });

    await expect(
      runEffect(
        service.submitEnrollmentAnswers(id, { serial: "SERIAL-1", answers: {} }),
      ),
    ).rejects.toMatchObject({
      message: "Sign in with a Mattrax account to continue.",
    });

    await expect(
      runEffect(
        service.submitEnrollmentAnswers(
          id,
          { serial: "SERIAL-1", answers: {} },
          { headers },
        ),
      ),
    ).resolves.toMatchObject({ stored: expect.any(Number) });
  });

  it("records the resulting access policy in the audit row", async () => {
    const { db, service } = makeContext();

    await patchAccess(service, {
      enrollmentAccess: "account",
      directoryEnrollmentEnabled: false,
    });

    const row = db.store.audit_log.find((entry) => entry.action === "enrollment.updated");

    expect(row?.metadata).toMatchObject({
      enrollmentAccess: "account",
      directoryEnrollmentEnabled: false,
    });
  });
});
