import { describe, expect, it } from "vitest";
import type { R2Bucket, R2Object } from "@mattrax/enterprise-core";
import {
  collectTenantStorageUsage,
  StorageUsageCache,
} from "../src/Tenant/storageUsage.ts";
import { runWithBucket } from "./helpers.js";

const object = (key: string, size: number, uploaded: string, fileName?: string): R2Object => ({
  key,
  version: "1",
  size,
  etag: "etag",
  httpEtag: "etag",
  uploaded: new Date(uploaded),
  ...(fileName ? { customMetadata: { fileName } } : {}),
});

const makeBucket = (objects: ReadonlyArray<R2Object>) => {
  const calls: Array<string | undefined> = [];

  const bucket: R2Bucket = {
    head: async () => null,
    get: async () => null,
    put: async () => {
      throw new Error("not used");
    },
    delete: async () => undefined,
    list: async (options) => {
      calls.push(options?.prefix);

      const matching = objects.filter((entry) => entry.key.startsWith(options?.prefix ?? ""));
      const offset = options?.cursor ? Number(options.cursor) : 0;
      const page = matching.slice(offset, offset + 2);
      const next = offset + page.length;

      return {
        objects: page,
        truncated: next < matching.length,
        cursor: next < matching.length ? String(next) : undefined,
        delimitedPrefixes: [],
      };
    },
  };

  return { bucket, calls };
};

describe("collectTenantStorageUsage", () => {
  it("sums only the tenant prefixes, groups by category and reports 30-day growth", async () => {
    const { bucket } = makeBucket([
      object("a/org-1/app-1/aaa", 100, "2026-11-20T10:00:00Z", "App.pkg"),
      object("p/org-1/policy-1/bbb", 300, "2026-10-01T10:00:00Z", "Payload.pkg"),
      object("backups/org-1/2026-11-10.json", 200, "2026-11-10T10:00:00Z"),
      object("handovers/org-1/archive-1.json", 50, "2026-11-21T10:00:00Z"),
      object("a/org-2/app-9/ccc", 999, "2026-11-20T10:00:00Z"),
      object("__readiness/probe", 50, "2026-11-20T10:00:00Z"),
    ]);

    const usage = await runWithBucket(
      collectTenantStorageUsage("org-1", new Date("2026-11-22T00:00:00Z")),
      bucket,
    );

    expect(usage.usedBytes).toBe(650);
    expect(usage.objectCount).toBe(4);
    expect(usage.truncated).toBe(false);
    expect(usage.categories).toEqual([
      {
        id: "applications",
        label: "Applications",
        bytes: 100,
        objects: 1,
        growthBytes: 100,
        growthObjects: 1,
      },
      {
        id: "policies",
        label: "Policy packages",
        bytes: 300,
        objects: 1,
        growthBytes: 0,
        growthObjects: 0,
      },
      {
        id: "backups",
        label: "Backups",
        bytes: 200,
        objects: 1,
        growthBytes: 200,
        growthObjects: 1,
      },
      {
        id: "handovers",
        label: "Handover archives",
        bytes: 50,
        objects: 1,
        growthBytes: 50,
        growthObjects: 1,
      },
    ]);
    expect(usage.largest.map((entry) => entry.key)).toEqual([
      "p/org-1/policy-1/bbb",
      "backups/org-1/2026-11-10.json",
      "a/org-1/app-1/aaa",
      "handovers/org-1/archive-1.json",
    ]);
    expect(usage.largest[0]?.fileName).toBe("Payload.pkg");
    expect(usage.largest[2]?.fileName).toBe("App.pkg");
  });

  it("keeps only the eight largest objects while scanning", async () => {
    const { bucket } = makeBucket(
      Array.from({ length: 20 }, (_, index) =>
        object(
          `backups/org-1/${String(index).padStart(2, "0")}.json`,
          index + 1,
          "2026-11-20T10:00:00Z",
        ),
      ),
    );

    const usage = await runWithBucket(
      collectTenantStorageUsage("org-1", new Date("2026-11-22T00:00:00Z")),
      bucket,
    );

    expect(usage.objectCount).toBe(20);
    expect(usage.usedBytes).toBe(210);
    expect(usage.largest).toHaveLength(8);
    // Newest wins ties only; size decides first.
    expect(usage.largest.map((entry) => entry.bytes)).toEqual([20, 19, 18, 17, 16, 15, 14, 13]);
  });

  it("serves a fresh scan from the cache without listing the bucket again", async () => {
    const { bucket, calls } = makeBucket([
      object("a/org-1/app-1/aaa", 100, "2026-11-20T10:00:00Z"),
    ]);
    const cache = new StorageUsageCache({ ttlMs: 60_000 });
    const scannedAt = new Date("2026-11-22T00:00:00Z");

    const first = await runWithBucket(collectTenantStorageUsage("org-1", scannedAt, cache), bucket);
    const callsAfterFirst = calls.length;
    const second = await runWithBucket(
      collectTenantStorageUsage("org-1", new Date("2026-11-22T00:00:30Z"), cache),
      bucket,
    );

    expect(callsAfterFirst).toBeGreaterThan(0);
    expect(calls).toHaveLength(callsAfterFirst);
    expect(second).toEqual(first);
    // The snapshot keeps its scan time so the dashboard reports its real age.
    expect(second.computedAt).toBe("2026-11-22T00:00:00.000Z");
  });

  it("rescans once the cached snapshot ages out", async () => {
    const { bucket, calls } = makeBucket([
      object("a/org-1/app-1/aaa", 100, "2026-11-20T10:00:00Z"),
    ]);
    const cache = new StorageUsageCache({ ttlMs: 60_000 });

    await runWithBucket(
      collectTenantStorageUsage("org-1", new Date("2026-11-22T00:00:00Z"), cache),
      bucket,
    );
    const callsAfterFirst = calls.length;

    const refreshed = await runWithBucket(
      collectTenantStorageUsage("org-1", new Date("2026-11-22T00:01:00Z"), cache),
      bucket,
    );

    expect(calls.length).toBeGreaterThan(callsAfterFirst);
    expect(refreshed.computedAt).toBe("2026-11-22T00:01:00.000Z");
  });

  it("evicts the least recently used tenant when the cache is full", () => {
    const cache = new StorageUsageCache({ maxTenants: 2 });
    const snapshot = (computedAt: string) => ({
      usedBytes: 0,
      objectCount: 0,
      categories: [],
      largest: [],
      truncated: false,
      computedAt,
    });

    cache.set("org-1", snapshot("2026-11-22T00:00:00.000Z"));
    cache.set("org-2", snapshot("2026-11-22T00:00:00.000Z"));
    // Touch org-1 so org-2 becomes the eviction candidate.
    expect(cache.get("org-1", new Date("2026-11-22T00:00:01Z"))).toBeDefined();
    cache.set("org-3", snapshot("2026-11-22T00:00:00.000Z"));

    expect(cache.get("org-1", new Date("2026-11-22T00:00:02Z"))).toBeDefined();
    expect(cache.get("org-2", new Date("2026-11-22T00:00:02Z"))).toBeUndefined();
    expect(cache.get("org-3", new Date("2026-11-22T00:00:02Z"))).toBeDefined();
  });
});
