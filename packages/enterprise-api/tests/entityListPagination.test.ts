import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { EnterpriseUnauthorized } from "@mattrax/enterprise-domain";
import { permissionForMethod } from "@mattrax/enterprise-identity";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  request,
  runEffect,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
} from "./helpers.js";

const origin = "https://enterprise.test";

const headers = { cookie: "mattrax_session=test" };

const timestamp = new Date("2026-11-01T00:00:00.000Z");

const makeContext = () => {
  const db = makeDb();

  const user = {
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  };

  db.store.account.push(user);

  const auth = {
    requireUser: (input: any) => {
      const inputHeaders =
        input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return inputHeaders.cookie
        ? Effect.succeed({ user })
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
      // SAFETY: the fake only implements the auth methods this test exercises.
      auth: auth as any,
      authSecret: "entity-list-test-secret",
    }),
  );

  return { db, service };
};

const makeTenant = async (context: ReturnType<typeof makeContext>) =>
  runEffect(context.service.createTenant(request(headers), { name: "Acme", slug: "acme" }));

const groupRow = (id: string, name: string, kind: "manual" | "dynamic" = "manual") => ({
  id,
  organizationId: "org",
  name,
  notes: null,
  kind,
  rules: null,
  directoryGroupId: null,
  lastEvaluatedAt: null,
  createdAt: timestamp,
  updatedAt: timestamp,
});

const policyRow = (id: string, name: string, priority = 0) => ({
  id,
  organizationId: "org",
  name,
  notes: null,
  priority,
  enabled: true,
  createdAt: timestamp,
  updatedAt: timestamp,
});

const applicationRow = (id: string, name: string, platform: "apple" | "win" | "android") => ({
  id,
  organizationId: "org",
  name,
  platform,
  bundleId: `com.example.${id}`,
  version: "1.0.0",
  source: "manifest" as const,
  manifestUrl: null,
  storeId: null,
  fileName: null,
  contentType: null,
  size: null,
  sha256: null,
  r2Key: null,
  notes: null,
  createdAt: timestamp,
  updatedAt: timestamp,
});

const seedGroups = (context: ReturnType<typeof makeContext>, tenantId: string) => {
  // Insert in reverse so the assertions prove the server's ordering, not the
  // insertion order.
  const rows = [
    groupRow("group-5", "Echo"),
    groupRow("group-4", "Delta"),
    groupRow("group-3", "Charlie"),
    groupRow("group-2", "Bravo"),
    groupRow("group-1", "Alpha"),
  ];

  context.db.store.enterprise_group.push(
    ...rows.map((row) => ({ ...row, organizationId: tenantId })),
  );

  context.db.store.group_device.push(
    { groupId: "group-5", deviceId: "device-1" },
    { groupId: "group-5", deviceId: "device-2" },
  );
  context.db.store.group_policy.push({ groupId: "group-4", policyId: "policy-1", mode: "include" });
};

const seedPolicies = (context: ReturnType<typeof makeContext>, tenantId: string) => {
  context.db.store.policy.push(
    { ...policyRow("policy-3", "Mike", 10), organizationId: tenantId },
    { ...policyRow("policy-1", "Zulu", 5), organizationId: tenantId },
    { ...policyRow("policy-2", "Alpha", 1), organizationId: tenantId },
  );

  context.db.store.configuration.push(
    {
      kind: "mttx.apple.passcode",
      policyId: "policy-2",
      scope: "device",
      data: {},
      hash: "hash-1",
    },
    {
      kind: "mttx.apple.restrictions",
      policyId: "policy-2",
      scope: "device",
      data: {},
      hash: "hash-2",
    },
  );
};

const seedApplications = (context: ReturnType<typeof makeContext>, tenantId: string) => {
  context.db.store.application.push(
    { ...applicationRow("app-1", "Chrome", "apple"), organizationId: tenantId },
    { ...applicationRow("app-2", "Slack", "apple"), organizationId: tenantId },
  );

  context.db.store.application_group.push({ groupId: "group-1", applicationId: "app-1" });
  context.db.store.application_device.push({ applicationId: "app-1", deviceId: "device-1" });
};

describe("paginated list permissions", () => {
  it("keeps the paginated reads on the same grant as the unpaginated lists", () => {
    expect(permissionForMethod("searchGroups")).toBe("groups.read");
    expect(permissionForMethod("searchPolicies")).toBe("policies.read");
    expect(permissionForMethod("searchApplications")).toBe("applications.read");
    expect(permissionForMethod("searchUsers")).toBe("members.read");
    expect(permissionForMethod("searchDirectoryGroups")).toBe("members.read");
  });
});

const seedUsers = (context: ReturnType<typeof makeContext>, tenantId: string) => {
  context.db.store.user.push(
    {
      id: "user-3",
      organizationId: tenantId,
      name: "Carol Danvers",
      email: "carol@acme.test",
      externalId: null,
      source: "manual",
      disabled: false,
      createdAt: timestamp,
      updatedAt: timestamp,
    },
    {
      id: "user-1",
      organizationId: tenantId,
      name: "Ada Lovelace",
      email: "ada@acme.test",
      externalId: "entra-1",
      source: "entra",
      disabled: false,
      createdAt: timestamp,
      updatedAt: timestamp,
    },
    {
      id: "user-2",
      organizationId: tenantId,
      name: "Bob Stone",
      email: "bob@example.test",
      externalId: null,
      source: "scim",
      disabled: true,
      createdAt: timestamp,
      updatedAt: timestamp,
    },
  );
};

describe("searchUsers pagination", () => {
  it("returns deterministic name-ordered pages with a light row", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedUsers(context, tenant.id);

    const first = await runEffect(
      context.service.searchUsers(request(headers), tenant.id, { limit: 2 }),
    );
    // Active is the picker default; the disabled row is not counted.
    expect(first.total).toBe(2);
    expect(first.users.map((user) => user.name)).toEqual(["Ada Lovelace", "Carol Danvers"]);
    // Pickers must not pay for the grouped counts the full list computes.
    expect(first.users[0]).not.toHaveProperty("groupCount");
    expect(first.users[0]).not.toHaveProperty("deviceCount");

    const disabled = await runEffect(
      context.service.searchUsers(request(headers), tenant.id, {
        status: "disabled",
        limit: 10,
      }),
    );

    expect(disabled.total).toBe(1);
    expect(disabled.users.map((user) => user.name)).toEqual(["Bob Stone"]);

    const all = await runEffect(
      context.service.searchUsers(request(headers), tenant.id, { status: "all", limit: 10 }),
    );

    expect(all.total).toBe(3);
    expect(first.users.map((user) => user.id)).not.toContain("user-2");
    expect(all.users.map((user) => user.id)).toEqual(["user-1", "user-2", "user-3"]);
  });

  it("searches name and email inside the page and the total", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedUsers(context, tenant.id);

    const byName = await runEffect(
      context.service.searchUsers(request(headers), tenant.id, { q: "ada" }),
    );
    const byEmail = await runEffect(
      context.service.searchUsers(request(headers), tenant.id, {
        q: "example.test",
        status: "disabled",
      }),
    );

    expect(byName.users.map((user) => user.id)).toEqual(["user-1"]);
    expect(byEmail.users.map((user) => user.id)).toEqual(["user-2"]);
    expect(byName.total).toBe(1);
    expect(byEmail.total).toBe(1);
  });
});

describe("searchDirectoryGroups pagination", () => {
  it("returns name-ordered pages with member counts and search", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    context.db.store.user_group.push(
      {
        id: "group-b",
        organizationId: tenant.id,
        name: "Bravo",
        source: "manual",
        createdAt: timestamp,
        updatedAt: timestamp,
      },
      {
        id: "group-a",
        organizationId: tenant.id,
        name: "Alpha",
        source: "graph",
        createdAt: timestamp,
        updatedAt: timestamp,
      },
    );
    context.db.store.user_group_member.push(
      { groupId: "group-a", userId: "user-1" },
      { groupId: "group-a", userId: "user-2" },
      { groupId: "group-b", userId: "user-1" },
    );

    const page = await runEffect(
      context.service.searchDirectoryGroups(request(headers), tenant.id, {
        limit: 1,
        q: "a",
      }),
    );

    expect(page.total).toBe(2);
    expect(page.groups.map((group) => group.name)).toEqual(["Alpha"]);
    expect(page.groups[0]?.memberCount).toBe(2);

    const searched = await runEffect(
      context.service.searchDirectoryGroups(request(headers), tenant.id, { q: "bravo" }),
    );

    expect(searched.groups.map((group) => group.name)).toEqual(["Bravo"]);
    expect(searched.groups[0]?.memberCount).toBe(1);
  });
});

describe("searchGroups pagination", () => {
  it("returns deterministic name-ordered pages and a total", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedGroups(context, tenant.id);

    const page = (offset: number) =>
      runEffect(context.service.searchGroups(request(headers), tenant.id, { limit: 2, offset }));

    const first = await page(0);
    const second = await page(2);
    const third = await page(4);

    expect(first.total).toBe(5);
    expect(first.groups.map((group) => group.name)).toEqual(["Alpha", "Bravo"]);
    expect(second.groups.map((group) => group.name)).toEqual(["Charlie", "Delta"]);
    expect(third.groups.map((group) => group.name)).toEqual(["Echo"]);
  });

  it("breaks name ties on id so a page boundary cannot repeat or skip a row", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    context.db.store.enterprise_group.push(
      { ...groupRow("group-b", "Same"), organizationId: tenant.id },
      { ...groupRow("group-a", "Same"), organizationId: tenant.id },
    );

    const page = await runEffect(
      context.service.searchGroups(request(headers), tenant.id, { limit: 10 }),
    );

    expect(page.groups.map((group) => group.id)).toEqual(["group-a", "group-b"]);
  });

  it("applies the encoded condition text to the page and the total", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedGroups(context, tenant.id);

    const encoded = await runEffect(
      context.service.searchGroups(request(headers), tenant.id, {
        query: "name in Alpha, Echo",
      }),
    );

    expect(encoded.total).toBe(2);
    expect(encoded.groups.map((group) => group.name)).toEqual(["Alpha", "Echo"]);
  });

  it("counts members and policies for the rows on the page", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedGroups(context, tenant.id);

    const page = await runEffect(
      context.service.searchGroups(request(headers), tenant.id, { limit: 5 }),
    );

    const byName = new Map(page.groups.map((group) => [group.name, group]));

    expect(byName.get("Echo")?.devicesCount).toBe(2);
    expect(byName.get("Delta")?.policiesCount).toBe(1);
  });
});

describe("searchPolicies pagination", () => {
  it("orders by name by default and by the requested column", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedPolicies(context, tenant.id);

    const byName = await runEffect(
      context.service.searchPolicies(request(headers), tenant.id, { limit: 10 }),
    );

    expect(byName.total).toBe(3);
    expect(byName.policies.map((policy) => policy.name)).toEqual(["Alpha", "Mike", "Zulu"]);

    const byPriority = await runEffect(
      context.service.searchPolicies(request(headers), tenant.id, {
        limit: 10,
        sort: "priority",
        direction: "desc",
      }),
    );

    expect(byPriority.policies.map((policy) => policy.name)).toEqual(["Mike", "Zulu", "Alpha"]);
  });

  it("pages without repeating rows and keeps the total stable", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedPolicies(context, tenant.id);

    const first = await runEffect(
      context.service.searchPolicies(request(headers), tenant.id, { limit: 2 }),
    );

    const second = await runEffect(
      context.service.searchPolicies(request(headers), tenant.id, { limit: 2, offset: 2 }),
    );

    expect(first.total).toBe(3);
    expect(second.total).toBe(3);
    expect(first.policies.map((policy) => policy.name)).toEqual(["Alpha", "Mike"]);
    expect(second.policies.map((policy) => policy.name)).toEqual(["Zulu"]);
  });

  it("filters by free text and keeps the per-row configuration count", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedPolicies(context, tenant.id);

    const found = await runEffect(
      context.service.searchPolicies(request(headers), tenant.id, { q: "mik" }),
    );

    expect(found.total).toBe(1);
    expect(found.policies[0]).toMatchObject({ name: "Mike", configurationCount: 0 });

    const alpha = await runEffect(
      context.service.searchPolicies(request(headers), tenant.id, {
        query: "name is Alpha",
      }),
    );

    expect(alpha.policies[0]).toMatchObject({ name: "Alpha", configurationCount: 2 });
  });
});

describe("legacy collection pagination", () => {
  const seedPeople = (context: ReturnType<typeof makeContext>, tenantId: string) => {
    context.db.store.user.push(
      {
        id: "user-2",
        organizationId: tenantId,
        name: "Bravo",
        email: "bravo@example.com",
        externalId: null,
        source: "manual",
        disabled: false,
        createdAt: timestamp,
        updatedAt: timestamp,
      },
      {
        id: "user-1",
        organizationId: tenantId,
        name: "Alpha",
        email: "alpha@example.com",
        externalId: null,
        source: "manual",
        disabled: false,
        createdAt: timestamp,
        updatedAt: timestamp,
      },
      {
        id: "user-3",
        organizationId: tenantId,
        name: "Charlie",
        email: "charlie@example.com",
        externalId: null,
        source: "manual",
        disabled: false,
        createdAt: timestamp,
        updatedAt: timestamp,
      },
    );
  };

  const seedDevices = (context: ReturnType<typeof makeContext>, tenantId: string) => {
    context.db.store.device.push(
      {
        id: "device-2",
        organizationId: tenantId,
        proto: "apple",
        name: "Bravo Mac",
        serial: "SERIAL-2",
        status: "enrolled",
        enrolledAt: timestamp,
        lastSeenAt: timestamp,
      },
      {
        id: "device-1",
        organizationId: tenantId,
        proto: "apple",
        name: "Alpha Mac",
        serial: "SERIAL-1",
        status: "enrolled",
        enrolledAt: timestamp,
        lastSeenAt: timestamp,
      },
      {
        id: "device-3",
        organizationId: tenantId,
        proto: "apple",
        name: "Charlie Mac",
        serial: "SERIAL-3",
        status: "enrolled",
        enrolledAt: timestamp,
        lastSeenAt: timestamp,
      },
    );
  };

  it("pages the legacy lists in name order and reports the tenant total", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedGroups(context, tenant.id);
    seedPolicies(context, tenant.id);
    seedApplications(context, tenant.id);
    seedPeople(context, tenant.id);
    seedDevices(context, tenant.id);

    const first = { limit: 2, offset: 0 };
    const second = { limit: 2, offset: 2 };

    const groups = await runEffect(context.service.listGroups(request(headers), tenant.id, first));
    const policies = await runEffect(
      context.service.listPolicies(request(headers), tenant.id, first),
    );
    const applications = await runEffect(
      context.service.listApplications(request(headers), tenant.id, first),
    );
    const users = await runEffect(context.service.listUsers(request(headers), tenant.id, first));
    const devices = await runEffect(
      context.service.listDevices(request(headers), tenant.id, second),
    );

    expect(groups).toMatchObject({ total: 5, rows: [{ name: "Alpha" }, { name: "Bravo" }] });
    expect(policies).toMatchObject({ total: 3, rows: [{ name: "Alpha" }, { name: "Mike" }] });
    expect(applications).toMatchObject({
      total: 2,
      applications: [{ name: "Chrome" }, { name: "Slack" }],
    });
    expect(users).toMatchObject({ total: 3, rows: [{ name: "Alpha" }, { name: "Bravo" }] });
    expect(devices).toMatchObject({ total: 3, rows: [{ name: "Charlie Mac" }] });
  });

  it("pages directory people and groups with separate totals", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    // Directory groups are the tenant's synced people groups, not device
    // groups: listDirectory reports the former.
    context.db.store.user_group.push(
      ...["Charlie", "Alpha", "Bravo"].map((name, index) => ({
        id: `group-${index}`,
        organizationId: tenant.id,
        name,
        source: "manual",
        createdAt: timestamp,
        updatedAt: timestamp,
      })),
    );

    seedPeople(context, tenant.id);

    const page = await runEffect(
      context.service.listDirectory(request(headers), tenant.id, { limit: 2, offset: 0 }),
    );

    expect(page.totalUsers).toBe(3);
    expect(page.totalGroups).toBe(3);
    expect(page.users.map((user) => user.name)).toEqual(["Alpha", "Bravo"]);
    expect(page.groups.map((group) => group.name)).toEqual(["Alpha", "Bravo"]);
  });

  it("bounds an oversized page and starts a negative offset at zero", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedPeople(context, tenant.id);

    const page = await runEffect(
      context.service.listUsers(request(headers), tenant.id, { limit: 10_000, offset: -5 }),
    );

    expect(page.total).toBe(3);
    expect(page.rows).toHaveLength(3);
  });
});

describe("searchApplications pagination", () => {
  it("pages in name order and reports assignment counts", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedApplications(context, tenant.id);

    const first = await runEffect(
      context.service.searchApplications(request(headers), tenant.id, { limit: 1 }),
    );

    const second = await runEffect(
      context.service.searchApplications(request(headers), tenant.id, { limit: 1, offset: 1 }),
    );

    expect(first.total).toBe(2);
    expect(first.applications.map((application) => application.name)).toEqual(["Chrome"]);
    expect(first.applications[0]).toMatchObject({ groupsCount: 1, devicesCount: 1 });
    expect(second.applications.map((application) => application.name)).toEqual(["Slack"]);
  });

  it("filters on the catalogue search text", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    seedApplications(context, tenant.id);

    const found = await runEffect(
      context.service.searchApplications(request(headers), tenant.id, { q: "slack" }),
    );

    expect(found.total).toBe(1);
    expect(found.applications.map((application) => application.name)).toEqual(["Slack"]);
  });
});

describe("searchDevices view=options", () => {
  it("skips group and OS-update enrichment while the default response keeps it", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);

    context.db.store.device.push({
      id: "device-1",
      organizationId: tenant.id,
      proto: "apple",
      status: "enrolled",
      name: "Device 1",
      enrolledAt: timestamp,
      lastSeenAt: timestamp,
    });
    context.db.store.enterprise_group.push({
      ...groupRow("group-1", "Engineering"),
      organizationId: tenant.id,
    });
    context.db.store.group_device.push({ groupId: "group-1", deviceId: "device-1" });

    const full = await runEffect(
      context.service.searchDevices(request(headers), tenant.id, { limit: 10 }),
    );
    const options = await runEffect(
      context.service.searchDevices(request(headers), tenant.id, {
        limit: 10,
        view: "options",
      }),
    );

    expect(full.devices[0]?.groups).toHaveLength(1);
    expect(options.devices[0]?.groups).toEqual([]);
    expect("osUpdate" in full.devices[0]!).toBe(true);
    expect("osUpdate" in options.devices[0]!).toBe(false);
  });
});

describe("directory search tenant isolation", () => {
  it("never returns another tenant's people or directory groups", async () => {
    const context = makeContext();
    const tenant = await makeTenant(context);
    const other = await runEffect(
      context.service.createTenant(request(headers), { name: "Other", slug: "other" }),
    );

    context.db.store.user.push({
      id: "user-other",
      organizationId: other.id,
      name: "Other Person",
      email: "other@example.test",
      externalId: null,
      source: "manual",
      disabled: false,
      createdAt: timestamp,
      updatedAt: timestamp,
    });
    context.db.store.user_group.push({
      id: "group-other",
      organizationId: other.id,
      name: "Other Group",
      source: "manual",
      createdAt: timestamp,
      updatedAt: timestamp,
    });

    const users = await runEffect(
      context.service.searchUsers(request(headers), tenant.id, { q: "other", limit: 10 }),
    );
    const groups = await runEffect(
      context.service.searchDirectoryGroups(request(headers), tenant.id, {
        q: "other",
        limit: 10,
      }),
    );

    expect(users.total).toBe(0);
    expect(users.users).toEqual([]);
    expect(groups.total).toBe(0);
    expect(groups.groups).toEqual([]);
  });
});
