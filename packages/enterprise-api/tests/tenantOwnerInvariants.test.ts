import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { EnterpriseForbidden } from "@mattrax/enterprise-domain";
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

const createTenant = async (context: ReturnType<typeof makeContext>) =>
  runEffect(context.service.createTenant(request(context.headers), { name: "Acme", slug: "acme" }));

const addMember = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  id: string,
  role: string,
) => {
  const now = new Date();

  context.db.store.account.push(
    userRow({ id, name: id, email: `${id}@example.com` }),
  );
  context.db.store.member.push({
    id: `member-${id}`,
    organizationId: tenantId,
    accountId: id,
    role,
    customRoleId: null,
    createdAt: now,
    updatedAt: now,
  });
};

const roleOf = (context: ReturnType<typeof makeContext>, accountId: string) =>
  context.db.store.member.find((member: any) => member.accountId === accountId)?.role;

/**
 * Run `compete` immediately before the handler's first transaction.
 *
 * Both requests read the owner set before that boundary; applying the other
 * request's committed change there reproduces the interleaving without relying
 * on real database concurrency (the fake store is single-threaded).
 */
const raceBeforeTransaction = (context: ReturnType<typeof makeContext>, compete: () => void) => {
  const original = context.db.transaction;
  let fired = false;

  context.db.transaction = (work: any) => {
    if (!fired) {
      fired = true;
      compete();
    }

    return original(work);
  };

  return () => {
    context.db.transaction = original;
  };
};

const demote = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  accountId: string,
  role: string,
) =>
  runEffect(
    context.service.patchTenantAccount(request(context.headers), tenantId, accountId, { role }),
  );

const remove = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  accountId: string,
) => runEffect(context.service.removeTenantAccount(request(context.headers), tenantId, accountId));

describe("tenant owner invariants", () => {
  it("re-reads the owner set under the lock before a concurrent demotion", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    addMember(context, tenant.id, "user-2", "owner");

    // The competing request demoted user-1 after this request read two owners.
    const restore = raceBeforeTransaction(context, () => {
      context.db.store.member.find((member: any) => member.accountId === "user-1").role = "admin";
    });

    await expect(demote(context, tenant.id, "user-2", "admin")).rejects.toBeInstanceOf(
      EnterpriseForbidden,
    );
    restore();

    // The stale snapshot must not let the second demotion commit.
    expect(roleOf(context, "user-1")).toBe("admin");
    expect(roleOf(context, "user-2")).toBe("owner");
  });

  it("refuses a removal that races another owner's demotion", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    addMember(context, tenant.id, "user-2", "owner");

    const restore = raceBeforeTransaction(context, () => {
      context.db.store.member.find((member: any) => member.accountId === "user-1").role = "admin";
    });

    await expect(remove(context, tenant.id, "user-2")).rejects.toBeInstanceOf(EnterpriseForbidden);
    restore();

    expect(roleOf(context, "user-2")).toBe("owner");
  });

  it("refuses a bulk demotion that races another owner's demotion", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    addMember(context, tenant.id, "user-2", "owner");

    const restore = raceBeforeTransaction(context, () => {
      context.db.store.member.find((member: any) => member.accountId === "user-1").role = "admin";
    });

    const result = await runEffect(
      context.service.patchTenantAccountRoles(request(context.headers), tenant.id, {
        accountIds: ["user-2"],
        role: "admin",
      }),
    );
    restore();

    expect(result).toEqual({ updated: [], failed: [{ id: "user-2", reason: "lastOwner" }] });
    expect(roleOf(context, "user-2")).toBe("owner");
  });

  it("still allows one of two owners to be demoted and removed", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    addMember(context, tenant.id, "user-2", "owner");

    await demote(context, tenant.id, "user-2", "admin");

    // The actor is the only owner left, so neither path may demote or remove
    // them.
    await expect(demote(context, tenant.id, "user-1", "admin")).rejects.toBeInstanceOf(
      EnterpriseForbidden,
    );
    await expect(remove(context, tenant.id, "user-1")).rejects.toBeInstanceOf(EnterpriseForbidden);

    expect(roleOf(context, "user-1")).toBe("owner");
    expect(roleOf(context, "user-2")).toBe("admin");
  });

  it("removes an owner only while another built-in owner remains", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    addMember(context, tenant.id, "user-2", "owner");

    await remove(context, tenant.id, "user-2");

    expect(roleOf(context, "user-2")).toBeUndefined();
    expect(roleOf(context, "user-1")).toBe("owner");
  });
});
