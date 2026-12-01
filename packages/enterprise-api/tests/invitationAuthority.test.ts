import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  EnterpriseForbidden,
  EnterpriseNotFound,
} from "@mattrax/enterprise-domain";
import type { Permission } from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { makeEmailTransport } from "@mattrax/enterprise-backend";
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

const makeContext = (options: { db?: any; user?: Partial<TestUser> } = {}) => {
  const db = options.db ?? makeDb();
  const user = userRow(options.user);

  if (!db.store.account.some((row: any) => row.id === user.id)) db.store.account.push(user);

  const email = makeEmailTransport(async () => {});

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
      email,
    }),
  );

  return { db, service, user, headers: { cookie: "mattrax_session=test" } };
};

const addUser = (context: ReturnType<typeof makeContext>, overrides: Partial<TestUser>) => {
  const user = userRow(overrides);
  context.db.store.account.push(user);

  return user;
};

const addMember = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  user: { id: string },
  role: string,
  customRoleId?: string | null,
) => {
  const now = new Date();

  context.db.store.member.push({
    id: `member-${user.id}`,
    organizationId: tenantId,
    accountId: user.id,
    role,
    customRoleId: customRoleId ?? null,
    createdAt: now,
    updatedAt: now,
  });
};

const createTenant = async (context: ReturnType<typeof makeContext>) =>
  runEffect(context.service.createTenant(request(context.headers), { name: "Acme", slug: "acme" }));

const createRole = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  name: string,
  permissions: ReadonlyArray<Permission>,
) =>
  runEffect(
    context.service.createTenantRole(request(context.headers), tenantId, { name, permissions }),
  );

const invite = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  payload: { email: string; role?: string; roleId?: string | null },
) => runEffect(context.service.inviteTenantAccount(request(context.headers), tenantId, payload));

const tokenFrom = (url: string) => {
  const token = new URL(url).searchParams.get("token");
  expect(token, "invite URL must carry a token").toBeTruthy();

  return token!;
};

const invitationRow = (context: ReturnType<typeof makeContext>, id: string) =>
  context.db.store.invitation.find((row: any) => row.id === id);

const memberFor = (context: ReturnType<typeof makeContext>, tenantId: string, accountId: string) =>
  context.db.store.member.find(
    (row: any) => row.organizationId === tenantId && row.accountId === accountId,
  );

const promote = (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  accountId: string,
  payload: { role?: string; roleId?: string | null },
) => runEffect(context.service.patchTenantAccount(request(context.headers), tenantId, accountId, payload));

describe("invitation delegated authority", () => {
  it("refuses acceptance after the inviter is demoted", async () => {
    const owner = makeContext();
    const tenant = await createTenant(owner);

    const admin = addUser(owner, {
      id: "user-2",
      name: "Admin",
      email: "admin@example.com",
    });
    addMember(owner, tenant.id, admin, "owner");

    const adminContext = makeContext({ db: owner.db, user: admin });

    const created = await invite(adminContext, tenant.id, {
      email: "invitee@example.com",
      role: "owner",
    });
    const token = tokenFrom(created.inviteUrl);

    // The owner who created the invitation loses the right to grant it.
    await promote(owner, tenant.id, admin.id, { role: "member" });
    expect(memberFor(owner, tenant.id, admin.id)?.role).toBe("member");

    const invitee = makeContext({
      db: owner.db,
      user: { id: "user-3", name: "Invitee", email: "invitee@example.com" },
    });

    await expect(
      runEffect(invitee.service.acceptInvitation(request(invitee.headers), { token })),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    expect(memberFor(owner, tenant.id, "user-3")).toBeUndefined();
    // The stale link is closed rather than left pending for a later retry.
    expect(invitationRow(owner, created.id)).toMatchObject({
      status: "canceled",
      tokenHash: null,
    });
  });

  it("refuses acceptance after the inviter is removed from the tenant", async () => {
    const owner = makeContext();
    const tenant = await createTenant(owner);

    const admin = addUser(owner, {
      id: "user-2",
      name: "Admin",
      email: "admin@example.com",
    });
    addMember(owner, tenant.id, admin, "admin");

    const adminContext = makeContext({ db: owner.db, user: admin });

    const created = await invite(adminContext, tenant.id, {
      email: "invitee@example.com",
      role: "admin",
    });
    const token = tokenFrom(created.inviteUrl);

    // Removing an administrator also cancels the invitations they created.
    await runEffect(
      owner.service.removeTenantAccount(request(owner.headers), tenant.id, admin.id),
    );
    expect(memberFor(owner, tenant.id, admin.id)).toBeUndefined();
    expect(invitationRow(owner, created.id)).toMatchObject({
      status: "canceled",
      tokenHash: null,
    });

    const invitee = makeContext({
      db: owner.db,
      user: { id: "user-3", name: "Invitee", email: "invitee@example.com" },
    });

    await expect(
      runEffect(invitee.service.acceptInvitation(request(invitee.headers), { token })),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
    expect(memberFor(owner, tenant.id, "user-3")).toBeUndefined();
  });

  it("cancels a delegated custom role that disappears before acceptance commits", async () => {
    const owner = makeContext();
    const tenant = await createTenant(owner);

    const custom = await createRole(owner, tenant.id, "Devices only", [
      "tenant.read",
      "devices.read",
    ]);

    const created = await invite(owner, tenant.id, {
      email: "race@example.com",
      roleId: custom.id,
    });
    const token = tokenFrom(created.inviteUrl);

    // The role is deleted after the handler's pre-transaction checks but
    // before its transaction reads the row the membership will reference.
    const originalTransaction = owner.db.transaction;
    owner.db.transaction = (work: any) => {
      owner.db.transaction = originalTransaction;
      owner.db.store.tenant_role = owner.db.store.tenant_role.filter(
        (row: any) => row.id !== custom.id,
      );

      return originalTransaction(work);
    };

    const invitee = makeContext({
      db: owner.db,
      user: { id: "user-3", name: "Invitee", email: "race@example.com" },
    });

    await expect(
      runEffect(invitee.service.acceptInvitation(request(invitee.headers), { token })),
    ).resolves.toEqual({ tenantId: tenant.id, alreadyMember: false });

    // The membership references the in-transaction role read, not a stale one.
    expect(memberFor(owner, tenant.id, "user-3")).toMatchObject({
      role: "member",
      customRoleId: null,
    });
  });

  it("refuses a custom-role invitation after the inviter loses that role", async () => {
    const owner = makeContext();
    const tenant = await createTenant(owner);

    const custom = await createRole(owner, tenant.id, "Helpdesk", [
      "tenant.read",
      "members.read",
      "members.write",
    ]);

    const helpdesk = addUser(owner, {
      id: "user-2",
      name: "Helpdesk",
      email: "helpdesk@example.com",
    });
    addMember(owner, tenant.id, helpdesk, "member", custom.id);

    const helpdeskContext = makeContext({ db: owner.db, user: helpdesk });

    const created = await invite(helpdeskContext, tenant.id, {
      email: "invitee@example.com",
      roleId: custom.id,
    });
    const token = tokenFrom(created.inviteUrl);

    // The delegated role is still present, but the inviter no longer holds it.
    await promote(owner, tenant.id, helpdesk.id, { role: "member" });
    expect(memberFor(owner, tenant.id, helpdesk.id)?.customRoleId).toBeNull();

    const invitee = makeContext({
      db: owner.db,
      user: { id: "user-3", name: "Invitee", email: "invitee@example.com" },
    });

    await expect(
      runEffect(invitee.service.acceptInvitation(request(invitee.headers), { token })),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    const membership = memberFor(owner, tenant.id, "user-3");
    expect(membership).toBeUndefined();
  });

  it("leaves invitations pending when the removal that would cancel them is refused", async () => {
    const owner = makeContext();
    const tenant = await createTenant(owner);

    // A second member keeps the "last tenant user" gate out of the way, so the
    // removal reaches the last-owner rule in the transaction.
    const other = addUser(owner, {
      id: "user-2",
      name: "Member",
      email: "member@example.com",
    });
    addMember(owner, tenant.id, other, "member");

    const created = await invite(owner, tenant.id, {
      email: "invitee@example.com",
      role: "admin",
    });

    await expect(
      runEffect(
        owner.service.removeTenantAccount(request(owner.headers), tenant.id, owner.user.id),
      ),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    expect(invitationRow(owner, created.id)).toMatchObject({ status: "pending" });
    expect(invitationRow(owner, created.id)?.tokenHash).toBeTruthy();
  });
});
