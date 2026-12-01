import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import type { DeviceSearchQuery } from "@mattrax/enterprise-domain/client";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const origin = "https://enterprise.test";
const now = new Date("2026-11-18T12:00:00.000Z");

type Context = ReturnType<typeof makeContext>;

type DeviceSeed = {
  id: string;
  name: string;
  serial: string;
  model: string;
  dmIdentifier: string;
  proto: string;
  status: string;
};

const device = (overrides: Partial<DeviceSeed>) => ({
  id: "device-1",
  organizationId: "org-1",
  proto: "apple",
  status: "enrolled",
  name: "MacBook Pro",
  serial: "C02XK1AB",
  model: "MacBook Pro",
  dmIdentifier: "APPLE-1",
  enrolledAt: now,
  lastSeenAt: now,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const makeContext = () => {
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
  db.store.organization.push({
    id: "org-1",
    name: "Acme",
    slug: "acme",
    createdAt: now,
    updatedAt: now,
  });
  db.store.member.push({
    id: "member-1",
    organizationId: "org-1",
    accountId: "user-1",
    role: "owner",
    customRoleId: null,
    createdAt: now,
    updatedAt: now,
  });

  db.store.device.push(
    device({}),
    device({
      id: "device-2",
      name: "Build Server",
      serial: "RACK-2",
      model: "Rack Mount",
      dmIdentifier: "WIN-2",
      proto: "win",
    }),
    device({
      id: "device-3",
      name: "Design Laptop",
      serial: "SERIAL-3",
      model: "Guild Model",
      dmIdentifier: "APPLE-3",
    }),
    device({
      id: "device-4",
      name: "Retiring Host",
      serial: "SERIAL-4",
      model: "Other Model",
      dmIdentifier: "APPLE-4",
      status: "unenrolling",
    }),
  );

  const auth = {
    requireUser: () => Effect.succeed({ user: db.store.account[0] }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: search never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake implements only the auth method this suite exercises.
      auth: auth as any,
      authSecret: "enterprise-test-secret",
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

const search = (context: Context, query: DeviceSearchQuery) =>
  runEffect(
    context.service.searchDevices(request(context.headers), "org-1", { limit: 50, ...query }),
  );

const ids = async (context: Context, query: DeviceSearchQuery) =>
  (await search(context, query)).devices.map((row: any) => row.id);

/**
 * The LIKE patterns the device SELECT actually asked for. Recorded by the fake
 * database, because the fake cannot evaluate MySQL index choices.
 */
const likePatterns = (context: Context) => {
  const reads = context.db.reads.filter(
    (read) => read.table === "device" && /"name" like/.test(read.sql),
  );

  expect(reads.length).toBeGreaterThan(0);

  return reads.flatMap((read) =>
    read.params.filter((param) => typeof param === "string" && param.includes("%")),
  ) as string[];
};

describe("device free-text search modes", () => {
  it("keeps substring matching as the default", async () => {
    const context = makeContext();

    // "guild" only appears inside a model name: the historical, documented
    // coverage that clients rely on.
    expect(await ids(context, { q: "guild" })).toEqual(["device-3"]);

    const patterns = likePatterns(context);

    expect(patterns).toContain("%guild%");
    expect(patterns.every((pattern) => pattern.startsWith("%"))).toBe(true);
  });

  it("turns a prefix search into leading-wildcard-free predicates", async () => {
    const context = makeContext();

    expect(await ids(context, { q: "MacBook", match: "prefix" })).toEqual(["device-1"]);
    // Prefix mode deliberately searches the indexed columns only; a model
    // substring is not part of its documented coverage.
    expect(await ids(context, { q: "guild", match: "prefix" })).toEqual([]);

    const patterns = likePatterns(context);

    expect(patterns).toContain("MacBook%");
    expect(patterns.every((pattern) => !pattern.startsWith("%"))).toBe(true);
  });

  it("uses the tenant-leading index columns for a prefix search", async () => {
    const context = makeContext();

    await search(context, { q: "APPLE", match: "prefix" });

    const deviceReads = context.db.reads.filter((candidate) => candidate.table === "device");
    const sql = deviceReads.map((candidate) => candidate.sql).join("\n");

    // Each prefix column is its own indexed range, combined with UNION so the
    // outer query only joins the matched ids back by primary key.
    expect(sql).toContain('"name" like');
    expect(sql).toContain('"serial" like');
    expect(sql).toContain('"dm_identifier" like');

    // The unindexed columns are not part of any branch: any of them would put
    // the tenant scan substring mode performs back on the plan.
    expect(sql).not.toContain('"model" like');
    expect(sql).not.toContain('"notes" like');
    expect(sql).not.toContain("date_format");
    expect(sql).not.toContain('"device_attribute"');
    expect(sql).not.toContain('"device_local_account"');
  });

  it("matches status labels by prefix instead of substring", async () => {
    const context = makeContext();

    expect(await ids(context, { q: "unenroll", match: "prefix" })).toEqual(["device-4"]);
    // Substring mode would find "enrolled" inside "roll"; prefix mode must not.
    expect(await ids(context, { q: "roll", match: "prefix" })).toEqual([]);
  });

  it("exports with the same mode as the on-screen search", async () => {
    const context = makeContext();

    const prefix = await runEffect(
      context.service.exportDevices(request(context.headers), "org-1", {
        q: "guild",
        match: "prefix",
      }),
    );
    const substring = await runEffect(
      context.service.exportDevices(request(context.headers), "org-1", { q: "guild" }),
    );

    expect(prefix.rowCount).toBe(0);
    expect(substring.rowCount).toBe(1);
    expect(substring.csv).toContain("Design Laptop");
  });
});
