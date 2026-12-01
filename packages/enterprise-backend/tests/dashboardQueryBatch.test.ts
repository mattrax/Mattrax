import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { DashboardQueryRequest } from "@mattrax/enterprise-domain";
import { runDashboardQueryBatch } from "../src/Dashboard/dashboardQuery.ts";
import { makeDb } from "./helpers.js";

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
