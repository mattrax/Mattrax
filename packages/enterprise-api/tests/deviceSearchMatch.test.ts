import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  FULLTEXT_PROBE_LIMIT,
  isSelectiveFullTextMatchCount,
} from "../src/deviceSearchSql.js";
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
  it("uses the documented probe threshold", () => {
    expect(isSelectiveFullTextMatchCount(0)).toBe(false);
    expect(isSelectiveFullTextMatchCount(1)).toBe(true);
    expect(isSelectiveFullTextMatchCount(FULLTEXT_PROBE_LIMIT - 1)).toBe(true);
    expect(isSelectiveFullTextMatchCount(FULLTEXT_PROBE_LIMIT)).toBe(false);
    expect(isSelectiveFullTextMatchCount(FULLTEXT_PROBE_LIMIT + 1)).toBe(false);
  });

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

  it("uses FULLTEXT for selective substring terms and verifies with LIKE", async () => {
    const context = makeContext();

    await ids(context, { q: "guild" });

    const sql = context.db.reads
      .filter((read) => read.table === "device")
      .map((read) => read.sql)
      .join("\n");

    expect(sql).toMatch(/against \(/i);
    expect(sql).toMatch(/"name" like/);
  });

  it("keeps LIKE for terms below the ngram token size", async () => {
    const context = makeContext();

    await ids(context, { q: "g" });

    const deviceSql = context.db.reads
      .filter((read) => read.table === "device")
      .map((read) => read.sql)
      .join("\n");

    expect(deviceSql).not.toMatch(/against \(/i);
  });

  it("uses the tenant-leading index columns for a prefix search", async () => {
    const context = makeContext();

    await search(context, { q: "APPLE", match: "prefix" });

    const deviceReads = context.db.reads.filter((candidate) => candidate.table === "device");
    // The fake re-evaluates the same subquery for the page and its count, so
    // collapse identical branch predicates before counting them.
    const branchSqls = [
      ...new Set(
        deviceReads.map((candidate) => candidate.sql).filter((sql) => /"\w+" like/.test(sql)),
      ),
    ];

    // Three separate branch reads, each a single indexed column. A single OR
    // read used to carry every LIKE; the union must not.
    expect(branchSqls).toHaveLength(3);

    for (const sql of branchSqls) expect(sql.match(/ like /g) ?? [], sql).toHaveLength(1);

    const branchSql = branchSqls.join("\n");

    expect(branchSql).toContain('"name" like');
    expect(branchSql).toContain('"serial" like');
    expect(branchSql).toContain('"dm_identifier" like');

    // Status is a filter, not a search branch: a broad status prefix made
    // MySQL abandon the index. No other column may join the union either.
    const sql = deviceReads.map((candidate) => candidate.sql).join("\n");

    expect(sql).not.toContain('"status"');
    expect(sql).not.toContain('"model" like');
    expect(sql).not.toContain('"notes" like');
    expect(sql).not.toContain("date_format");
    expect(sql).not.toContain('"device_attribute"');
    expect(sql).not.toContain('"device_local_account"');
  });

  it("leaves status to the filter and substring mode", async () => {
    const context = makeContext();

    // Status has no selective prefix path: including it made a broad prefix
    // scan the tenant, so prefix mode does not search it.
    expect(await ids(context, { q: "unenroll", match: "prefix" })).toEqual([]);
    expect(await ids(context, { q: "unenrolling" })).toEqual(["device-4"]);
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
