import { describe, expect, it } from "vitest";
import type { DeviceQuery } from "@mattrax/enterprise-domain";
import { deviceQueryNeedsApplications, loadDeviceSnapshots } from "@mattrax/enterprise-backend";
import { makeDb, runEffect, schema } from "./helpers.js";

const now = new Date("2026-11-10T12:00:00.000Z");

const query = (input: Partial<DeviceQuery>): DeviceQuery => ({ version: 1, ...input });

/**
 * Record which tables `loadDeviceSnapshots` reads. The fake DB has no query
 * log, so the test wraps the builder's `from` and compares the table reference.
 */
const trackReads = (db: ReturnType<typeof makeDb>) => {
  const reads = new Set<string>();
  const select = db.select.bind(db);

  db.select = ((...args: unknown[]) => {
    const builder = (select as (...input: unknown[]) => any)(...args);
    const from = builder.from.bind(builder);

    builder.from = (table: unknown) => {
      if (table === schema.deviceApplication) reads.add("device_application");

      return from(table);
    };

    return builder;
  }) as typeof db.select;

  return reads;
};

describe("deviceQueryNeedsApplications", () => {
  it("only asks for the inventory when a rule filters on applications", () => {
    expect(deviceQueryNeedsApplications(query({}))).toBe(false);
    expect(
      deviceQueryNeedsApplications(
        query({ all: [{ field: "platform", op: "eq", value: "apple" }] }),
      ),
    ).toBe(false);
    expect(
      deviceQueryNeedsApplications(
        query({ all: [{ field: "application", op: "has", value: "com.example.app" }] }),
      ),
    ).toBe(true);
    expect(
      deviceQueryNeedsApplications(
        query({ any: [{ field: "application", op: "lacks", value: "com.example.app" }] }),
      ),
    ).toBe(true);
    expect(
      deviceQueryNeedsApplications(
        query({ none: [{ field: "application", op: "has", value: "com.example.app" }] }),
      ),
    ).toBe(true);
  });
});

describe("loadDeviceSnapshots", () => {
  const seed = () => {
    const db = makeDb({
      organization: [
        {
          id: "org-1",
          name: "Org",
          slug: "org",
          localAccountHealthEnabled: false,
          createdAt: now,
          updatedAt: now,
        },
      ],
      device: [
        {
          id: "device-1",
          organizationId: "org-1",
          proto: "apple",
          status: "enrolled",
          name: "Mac",
          serial: "SERIAL-1",
          model: "MacBook Pro",
          osVersion: "14.4.1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
      device_application: [
        {
          deviceId: "device-1",
          organizationId: "org-1",
          bundleId: "com.example.app",
          name: "Example",
          version: "1.0",
        },
      ],
    });

    return db;
  };

  it("skips the application scan for health-only views", async () => {
    const db = seed();
    const reads = trackReads(db);

    const [snapshot] = await runEffect(loadDeviceSnapshots(db, "org-1", undefined, {
      includeApplications: false,
    }));

    expect(reads.has("device_application")).toBe(false);
    expect(snapshot!.applications).toEqual([]);
    expect(snapshot!.health.level).toBeTruthy();
  });

  it("loads applications when a rule needs them", async () => {
    const db = seed();
    const reads = trackReads(db);

    const [snapshot] = await runEffect(loadDeviceSnapshots(db, "org-1", undefined, {
      includeApplications: true,
    }));

    expect(reads.has("device_application")).toBe(true);
    expect(snapshot!.applications).toEqual([{ bundleId: "com.example.app", name: "Example" }]);
  });
});
