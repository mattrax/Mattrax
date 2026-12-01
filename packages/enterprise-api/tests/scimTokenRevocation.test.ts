import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { EnterpriseNotFound } from "@mattrax/enterprise-domain";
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

const authSecret = "enterprise-test-secret";

type TestUser = {
  id: string;
  name: string;
  email: string;
  emailVerified: boolean;
  image: string | null;
  createdAt: Date;
  updatedAt: Date;
};

const userRow = (overrides: Partial<TestUser> = {}): TestUser => {
  const now = new Date();

  return {
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  };
};

const makeContext = (options: { db?: any } = {}) => {
  const db = options.db ?? makeDb();
  const user = userRow();

  if (!db.store.account.some((row: any) => row.id === user.id)) db.store.account.push(user);

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie ? Effect.succeed({ user }) : Effect.fail(new Error("Unauthenticated"));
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
      // SAFETY: these tests never reach storage; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake implements only the auth methods these tests exercise.
      auth: auth as any,
      authSecret,
    }),
  );

  return { db, service, user, headers: { cookie: "mattrax_session=test" } };
};

const addScimToken = (
  db: any,
  token: {
    readonly id: string;
    readonly organizationId: string;
    readonly revokedAt?: Date | null;
  },
) => {
  const now = new Date();

  db.store.scim_token.push({
    id: token.id,
    organizationId: token.organizationId,
    name: token.id,
    tokenHash: `hash-${token.id}`,
    lastUsedAt: null,
    expiresAt: null,
    revokedAt: token.revokedAt ?? null,
    createdAt: now,
    updatedAt: now,
  });
};

const scimAudits = (db: any, tenantId: string) =>
  db.store.audit_log.filter(
    (row: any) => row.action === "scim.token_revoked" && row.organizationId === tenantId,
  );

describe("SCIM token revocation", () => {
  it("revokes an active token once and audits only that transition", async () => {
    const context = makeContext();
    const tenant = await runEffect(
      context.service.createTenant(request(context.headers), { name: "Acme", slug: "acme" }),
    );

    addScimToken(context.db, { id: "scim-1", organizationId: tenant.id });

    await expect(
      runEffect(
        context.service.revokeScimToken(request(context.headers), tenant.id, "scim-1"),
      ),
    ).resolves.toEqual({ status: "ok" });

    const token = context.db.store.scim_token.find((row: any) => row.id === "scim-1");
    expect(token.revokedAt).toBeInstanceOf(Date);
    expect(scimAudits(context.db, tenant.id)).toHaveLength(1);

    // DELETE is idempotent: repeating the revocation succeeds, but it is not a
    // new active -> revoked transition and must not add another audit row.
    await expect(
      runEffect(
        context.service.revokeScimToken(request(context.headers), tenant.id, "scim-1"),
      ),
    ).resolves.toEqual({ status: "ok" });
    expect(scimAudits(context.db, tenant.id)).toHaveLength(1);
  });

  it("refuses a token that does not exist or belongs to another tenant", async () => {
    const context = makeContext();
    const tenant = await runEffect(
      context.service.createTenant(request(context.headers), { name: "Acme", slug: "acme" }),
    );
    const other = await runEffect(
      context.service.createTenant(request(context.headers), { name: "Other", slug: "other" }),
    );

    addScimToken(context.db, { id: "scim-other", organizationId: other.id });

    await expect(
      runEffect(
        context.service.revokeScimToken(request(context.headers), tenant.id, "missing-token"),
      ),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);

    await expect(
      runEffect(
        context.service.revokeScimToken(request(context.headers), tenant.id, "scim-other"),
      ),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);

    // A refused call never touches the other tenant's token or the caller's
    // audit history.
    expect(
      context.db.store.scim_token.find((row: any) => row.id === "scim-other").revokedAt,
    ).toBeNull();
    expect(scimAudits(context.db, tenant.id)).toHaveLength(0);
    expect(scimAudits(context.db, other.id)).toHaveLength(0);
  });
});
