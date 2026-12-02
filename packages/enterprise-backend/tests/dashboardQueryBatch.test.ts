import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { DashboardQueryRequest } from "@mattrax/enterprise-domain";
import { runDashboardQueryBatch } from "../src/Dashboard/dashboardQuery.ts";
import { makeDb, makeOrganization } from "./helpers.js";

const now = new Date("2026-11-01T00:00:00.000Z");

const user = (overrides: {
  id: string;
  organizationId?: string;
  name: string;
  source?: "manual" | "entra" | "scim" | "google";
  disabled?: boolean;
}) => ({
  id: overrides.id,
  organizationId: overrides.organizationId ?? "org-1",
  name: overrides.name,
  email: `${overrides.id}@example.com`,
  externalId: null,
  source: overrides.source ?? "manual",
  disabled: overrides.disabled ?? false,
  createdAt: now,
  updatedAt: now,
});

/** Count `SELECT ... FROM` executions without reaching into the query builder. */
const countingSelects = (db: ReturnType<typeof makeDb>) => {
  let reads = 0;
  const select = db.select.bind(db) as (fields?: any) => any;

  (db as any).select = (fields?: any) => {
    const builder = select(fields);
    const from = builder.from.bind(builder);

    builder.from = (table: any) => {
      reads++;
      return from(table);
    };

    return builder;
  };

  return () => reads;
};

const userWidget = (overrides: Partial<DashboardQueryRequest> = {}): DashboardQueryRequest => ({
  dataset: "users",
  query: { all: [] },
  ...overrides,
});

describe("runDashboardQueryBatch user widgets", () => {
  it("reads the tenant directory once for 24 user widgets", async () => {
    const db = makeDb();

    db.store.user.push(
      user({ id: "user-1", name: "Ada", source: "manual" }),
      user({ id: "user-2", name: "Grace", source: "entra", disabled: true }),
      user({ id: "user-3", name: "Linus", source: "entra" }),
      user({ id: "user-other", name: "Other tenant", organizationId: "org-2" }),
    );

    const reads = countingSelects(db);

    // Four distinct questions repeated six times: the batch caps at 24 queries.
    const variants = [
      userWidget(),
      userWidget({ userFilter: { status: "active" } }),
      userWidget({ userFilter: { status: "disabled" } }),
      userWidget({ groupBy: "source" }),
    ];
    const queries = Array.from({ length: 24 }, (_, index) => variants[index % variants.length]!);

    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(db, "org-1", queries),
    );

    // One directory read for the whole batch, independent of widget count.
    expect(reads()).toBe(1);
    expect(results).toHaveLength(24);

    // Totals, buckets and rows survive the shared snapshot.
    expect(results[0]).toMatchObject({ total: 3, buckets: [] });
    expect(results[0]!.rows.map((row) => row.id)).toEqual(["user-1", "user-2", "user-3"]);

    expect(results[1]).toMatchObject({ total: 2 });
    expect(results[1]!.rows.map((row) => row.name)).toEqual(["Ada", "Linus"]);

    expect(results[2]).toMatchObject({ total: 1 });
    expect(results[2]!.rows[0]).toMatchObject({ name: "Grace", status: "Disabled" });

    expect(results[3]!.buckets).toEqual([
      { label: "Entra", value: 2 },
      { label: "Manual", value: 1 },
    ]);

    // Every repeated variant returns the same answer as its first occurrence.
    for (let index = 0; index < queries.length; index++)
      expect(results[index]).toEqual(results[index % variants.length]);
  });

  it("does not load a device snapshot for user-only widgets", async () => {
    const db = makeDb();

    db.store.user.push(user({ id: "user-1", name: "Ada" }));

    const reads = countingSelects(db);
    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(db, "org-1", [userWidget({ countOnly: true })]),
    );

    expect(reads()).toBe(1);
    expect(results).toEqual([{ total: 1, buckets: [], rows: [] }]);
  });
});

describe("runDashboardQueryBatch usage widgets", () => {
  // The dashboard evaluates "last 30 days" against the real clock; seed a day
  // that is inside it regardless of when the suite runs.
  const today = new Date();
  const usageDay = new Date(today.getTime() - 24 * 60 * 60 * 1_000)
    .toISOString()
    .slice(0, 10);

  const installed = (bundleId: string, name: string) => ({
    deviceId: "device-1",
    organizationId: "org-1",
    bundleId,
    name,
    version: "1.0",
    shortVersion: null,
    publisher: null,
    bundleSize: null,
    dynamicSize: null,
    hasUpdateAvailable: false,
    isManaged: true,
    lastReportedAt: today,
  });

  const licence = (id: string, identifier: string, name: string) => ({
    id,
    organizationId: "org-1",
    name,
    vendor: null,
    platform: "apple",
    identifier,
    licenseMetric: "per-device",
    seatsOwned: 1,
    renewalAt: null,
    annualCostCents: null,
    currency: null,
    notes: null,
    createdAt: now,
    updatedAt: now,
  });

  const seed = () => {
    const db = makeDb();

    db.store.organization.push(makeOrganization({ id: "org-1", name: "Org", slug: "org-1" }));
    db.store.device.push({
      id: "device-1",
      organizationId: "org-1",
      proto: "apple",
      status: "enrolled",
      name: "Mac",
      osEdition: "macOS",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.device_application.push(
      installed("com.example.used", "Used App"),
      installed("com.example.unused", "Unused App"),
    );
    db.store.application_usage_daily.push({
      deviceId: "device-1",
      organizationId: "org-1",
      bundleId: "com.example.used",
      name: "Used App",
      platform: "apple",
      day: usageDay,
      activeSeconds: 3_600,
      lastReportedAt: today,
    });
    db.store.licensed_software.push(
      licence("lic-1", "com.example.used", "Used App"),
      licence("lic-2", "com.example.unused", "Unused App"),
    );

    return db;
  };

  it("projects top apps, unused titles and status buckets from one report", async () => {
    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(seed(), "org-1", [
        { dataset: "usage", query: { all: [] } },
        { dataset: "usage", query: { all: [] }, licenceStatus: "unused" },
        { dataset: "usage", query: { all: [] }, groupBy: "licenceStatus" },
      ]),
    );

    expect(results[0]).toMatchObject({ total: 2 });
    expect(results[0]!.rows[0]).toMatchObject({
      name: "Used App",
      usageSeconds: 3_600,
      usedLast30Days: 1,
      licenceStatus: "compliant",
      seatsOwned: 1,
      deviceCount: 1,
    });
    expect(results[0]!.rows[1]).toMatchObject({
      name: "Unused App",
      usageSeconds: 0,
      licenceStatus: "unused",
    });

    expect(results[1]!.rows.map((row) => row.name)).toEqual(["Unused App"]);

    expect(results[2]!.buckets).toEqual([
      { label: "Compliant", value: 1 },
      { label: "Unused", value: 1 },
    ]);
  });

  it("returns an empty result when the caller cannot read applications", async () => {
    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(
        seed(),
        "org-1",
        [{ dataset: "usage", query: { all: [] } }],
        undefined,
        false,
      ),
    );

    expect(results).toEqual([{ total: 0, buckets: [], rows: [] }]);
  });
});
