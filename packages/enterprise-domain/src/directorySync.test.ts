import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  DirectorySyncCounts,
  EntraDirectorySyncResult,
  EntraDirectorySyncStatus,
  GoogleDirectorySyncResult,
  GoogleDirectorySyncStatus,
} from "./Tenant.ts";

const decodeCounts = Schema.decodeUnknownSync(DirectorySyncCounts);

const entraStatus = (lastCounts: unknown) =>
  Schema.decodeUnknownSync(EntraDirectorySyncStatus)({
    configured: true,
    enabled: true,
    status: "ok",
    lastCounts,
    syncIntervalMinutes: 60,
  });

describe("directory sync counts", () => {
  it("keeps the provider-optional domain count", () => {
    expect(decodeCounts({ users: 2, groups: 1 })).toEqual({ users: 2, groups: 1 });
    expect(decodeCounts({ users: 2, groups: 1, domains: 0 })).toEqual({
      users: 2,
      groups: 1,
      domains: 0,
    });
  });

  it("rejects a renamed count instead of carrying it as unknown JSON", () => {
    expect(() => decodeCounts({ users: 2, groupsCount: 1 })).toThrow();
  });

  it("decodes stored counts on both sync statuses", () => {
    expect(entraStatus({ users: 2, groups: 1, domains: 1 }).lastCounts).toEqual({
      users: 2,
      groups: 1,
      domains: 1,
    });

    expect(
      Schema.decodeUnknownSync(GoogleDirectorySyncStatus)({
        configured: true,
        enabled: true,
        status: "ok",
        lastCounts: { users: 2, groups: 1 },
        syncIntervalMinutes: 60,
        adminDirectoryUrl: "https://admin.google.com",
      }).lastCounts,
    ).toEqual({ users: 2, groups: 1 });

    expect(() => entraStatus({ users: 2, groupsCount: 1 })).toThrow();
  });

  it("keeps the count fields on the sync results", () => {
    expect(
      Schema.decodeUnknownSync(EntraDirectorySyncResult)({
        status: "ok",
        users: 2,
        groups: 1,
        domains: 1,
      }),
    ).toEqual({ status: "ok", users: 2, groups: 1, domains: 1 });

    expect(
      Schema.decodeUnknownSync(GoogleDirectorySyncResult)({
        status: "ok",
        users: 2,
        groups: 1,
      }),
    ).toEqual({ status: "ok", users: 2, groups: 1 });
  });
});
