import { QueryClient } from "@tanstack/solid-query";
import { describe, expect, it } from "vitest";
import { createBillingQueries } from "./billing-queries";
import type { Enterprise } from "./clients";

const usage = {
  usedBytes: 0,
  objectCount: 0,
  categories: [],
  largest: [],
  truncated: false,
  computedAt: "2026-11-01T00:00:00.000Z",
};

describe("storage usage queries", () => {
  it("bypasses the stale window when a manual refresh is requested", async () => {
    const refreshes: boolean[] = [];

    // SAFETY: this test only reaches storageUsage; the other client domains
    // are never called by createBillingQueries.
    const partial: Partial<Enterprise> = {
      storageUsage: async (_tenantId, refresh = false) => {
        refreshes.push(refresh);

        return usage;
      },
    };
    const api = partial as Enterprise;

    const client = new QueryClient({
      defaultOptions: { queries: { staleTime: 30_000, retry: false } },
    });
    const queries = createBillingQueries(api);

    await client.fetchQuery(queries.storageUsage("tenant-1"));
    expect(refreshes).toEqual([false]);

    // A fresh cache is served without touching the endpoint.
    await client.fetchQuery(queries.storageUsage("tenant-1"));
    expect(refreshes).toEqual([false]);

    // The refresh options carry staleTime 0, so fetchQuery must call the
    // endpoint even though the normal key is still fresh.
    await client.fetchQuery(queries.storageUsage("tenant-1", true));
    expect(refreshes).toEqual([false, true]);
  });
});
