import { Effect } from "effect";
import type { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  assignVppLicence,
  releaseVppLicence,
  saveVppToken,
  syncScheduledVppAssets,
  syncVppAssets,
} from "./vppService.js";
import type {
  VppAssetRecord,
  VppAssignmentRecord,
  VppCatalogueEntry,
  VppStore,
  VppTenantRecord,
} from "./vppStore.js";

/**
 * These tests exercise Apps and Books orchestration against an in-memory store
 * and a mocked Apple HTTP client. Nothing here imports Drizzle, the tenant
 * schema or a database handle: the service only knows the `VppStore` port.
 */

const authSecret = "vpp-service-secret";
const organizationId = "org-1";

const contentToken = (overrides: Schema.JsonObject = {}) =>
  btoa(
    JSON.stringify({
      token: "vpp-org-token",
      expDate: "2030-11-08T22:33:22+0000",
      orgName: "ORG12345",
      ...overrides,
    }),
  );

const jsonResponse = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

const makeFetch = (options: { assets?: Array<Schema.JsonObject> } = {}) => {
  const calls: Array<{ url: string; init?: RequestInit }> = [];

  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    calls.push({ url, init });

    if (url.includes("/v2/assets/associate")) return jsonResponse({ eventId: "associate-1" });

    if (url.includes("/v2/assets/disassociate")) return jsonResponse({ eventId: "disassociate-1" });

    if (url.includes("/v2/assets"))
      return jsonResponse({ assets: options.assets ?? [], totalPages: 1 });

    return jsonResponse({ errorMessage: `Unexpected URL ${url}` }, 500);
  }) satisfies typeof globalThis.fetch;

  return { fetchImpl, calls };
};

const makeFakeVppStore = () => {
  const state = {
    tenant: undefined as VppTenantRecord | undefined,
    catalogue: [] as VppCatalogueEntry[],
    assets: [] as VppAssetRecord[],
    assignments: [] as VppAssignmentRecord[],
    devices: new Map<string, string | null>(),
    nextCatalogueId: 1,
    /** Row counts of each chunk written, so tests can assert batching. */
    chunks: [] as number[],
    /** Fail every chunk write once this many chunks have been written. */
    failAfterChunks: null as number | null,
  };

  const store: VppStore = {
    loadTenant: () => Effect.succeed(state.tenant),
    listTenants: () => Effect.succeed(state.tenant ? [state.tenant] : []),
    insertTenant: (organizationId, patch) =>
      Effect.sync(() => {
        const timestamp = new Date();
        state.tenant = {
          organizationId,
          encryptedToken: "",
          tokenExpiry: null,
          appleOrgId: null,
          status: "unconfigured",
          lastSyncedAt: null,
          lastError: null,
          syncCheckpoint: null,
          createdAt: timestamp,
          updatedAt: timestamp,
          ...patch,
        };
      }),
    updateTenant: (_organizationId, patch) =>
      Effect.sync(() => {
        if (!state.tenant) return;
        state.tenant = {
          ...state.tenant,
          ...patch,
          updatedAt: patch.updatedAt ?? new Date(),
        };
      }),
    deleteTenant: () =>
      Effect.sync(() => {
        state.tenant = undefined;
        state.catalogue = [];
        state.assets = [];
        state.assignments = [];
      }),
    listCatalogue: () => Effect.succeed(state.catalogue),
    insertCatalogue: (_organizationId, entry) =>
      Effect.sync(() => {
        state.catalogue.push({ id: `app-${state.nextCatalogueId++}`, ...entry });
      }),
    updateCatalogue: (_organizationId, id, patch) =>
      Effect.sync(() => {
        const index = state.catalogue.findIndex((entry) => entry.id === id);

        if (index >= 0) state.catalogue[index] = { ...state.catalogue[index]!, ...patch };
      }),
    listAssets: () => Effect.succeed(state.assets),
    findAsset: (_organizationId, adamId) =>
      Effect.succeed(state.assets.find((asset) => asset.adamId === adamId)),
    insertAsset: (organizationId, asset) =>
      Effect.sync(() => {
        state.assets.push({
          organizationId,
          adamId: asset.adamId,
          name: asset.name ?? `App ${asset.adamId}`,
          bundleId: asset.bundleId ?? null,
          totalLicenses: asset.totalLicenses ?? 0,
          availableLicenses: asset.availableLicenses ?? 0,
          assignedLicenses: asset.assignedLicenses ?? 0,
          retiredLicenses: asset.retiredLicenses ?? 0,
          pricingParam: asset.pricingParam ?? null,
          deviceAssignable: asset.deviceAssignable ?? false,
          revocable: asset.revocable ?? false,
          productType: asset.productType ?? null,
          supportedPlatforms: asset.supportedPlatforms ?? null,
          lastSyncedAt: asset.lastSyncedAt ?? null,
          createdAt: asset.createdAt,
          updatedAt: asset.updatedAt ?? asset.createdAt,
        });
      }),
    // Mirrors MySQL's INSERT ... ON DUPLICATE KEY UPDATE on
    // (organization, adam_id): the existing row keeps createdAt.
    writeAssetChunk: (_organizationId, chunk, checkpoint) =>
      Effect.gen(function* () {
        if (state.failAfterChunks !== null && state.chunks.length >= state.failAfterChunks)
          return yield* Effect.fail(new Error("simulated chunk write failure"));

        state.chunks.push(chunk.assets.length);

        for (const asset of chunk.assets) {
          const existing = state.assets.find((row) => row.adamId === asset.adamId);

          const row: VppAssetRecord = {
            organizationId,
            adamId: asset.adamId,
            name: asset.name ?? `App ${asset.adamId}`,
            bundleId: asset.bundleId ?? null,
            totalLicenses: asset.totalLicenses ?? 0,
            availableLicenses: asset.availableLicenses ?? 0,
            assignedLicenses: asset.assignedLicenses ?? 0,
            retiredLicenses: asset.retiredLicenses ?? 0,
            pricingParam: asset.pricingParam ?? null,
            deviceAssignable: asset.deviceAssignable ?? false,
            revocable: asset.revocable ?? false,
            productType: asset.productType ?? null,
            supportedPlatforms: asset.supportedPlatforms ?? null,
            lastSyncedAt: asset.lastSyncedAt ?? null,
            createdAt: existing?.createdAt ?? asset.createdAt,
            updatedAt: asset.updatedAt ?? asset.createdAt,
          };

          if (existing) state.assets[state.assets.indexOf(existing)] = row;
          else state.assets.push(row);
        }

        for (const entry of chunk.catalogue)
          state.catalogue.push({ id: `app-${state.nextCatalogueId++}`, ...entry });

        if (state.tenant) state.tenant = { ...state.tenant, syncCheckpoint: checkpoint };
      }),
    markAssetsUnavailable: (_organizationId, adamIds) =>
      Effect.sync(() => {
        const stale = new Set(adamIds);

        state.assets = state.assets.map((asset) =>
          stale.has(asset.adamId)
            ? {
                ...asset,
                totalLicenses: 0,
                availableLicenses: 0,
                assignedLicenses: 0,
                retiredLicenses: 0,
              }
            : asset,
        );
      }),
    updateAsset: (_organizationId, adamId, patch) =>
      Effect.sync(() => {
        const index = state.assets.findIndex((asset) => asset.adamId === adamId);

        if (index >= 0)
          state.assets[index] = {
            ...state.assets[index]!,
            ...patch,
            updatedAt: patch.updatedAt ?? new Date(),
          };
      }),
    findDevice: (_organizationId, deviceId) =>
      Effect.succeed(
        state.devices.has(deviceId)
          ? { id: deviceId, serial: state.devices.get(deviceId)! }
          : undefined,
      ),
    findDevices: (_organizationId, deviceIds) =>
      Effect.succeed(
        deviceIds.flatMap((deviceId) =>
          state.devices.has(deviceId)
            ? [{ id: deviceId, serial: state.devices.get(deviceId)! }]
            : [],
        ),
      ),
    listAssignments: (_organizationId, adamId) =>
      Effect.succeed(state.assignments.filter((assignment) => assignment.adamId === adamId)),
    insertAssignments: (organizationId, assignments) =>
      Effect.sync(() => {
        for (const assignment of assignments)
          state.assignments.push({
            organizationId,
            deviceId: assignment.deviceId,
            adamId: assignment.adamId,
            serial: assignment.serial ?? "",
            pricingParam: assignment.pricingParam ?? null,
            state: assignment.state ?? "assigned",
            eventId: assignment.eventId ?? null,
            lastError: assignment.lastError ?? null,
            createdAt: assignment.createdAt,
            updatedAt: assignment.updatedAt ?? assignment.createdAt,
          });
      }),
    findAssignment: (_organizationId, deviceId, adamId) =>
      Effect.succeed(
        state.assignments.find(
          (assignment) => assignment.deviceId === deviceId && assignment.adamId === adamId,
        ),
      ),
    insertAssignment: (organizationId, assignment) =>
      Effect.sync(() => {
        state.assignments.push({
          organizationId,
          deviceId: assignment.deviceId,
          adamId: assignment.adamId,
          serial: assignment.serial ?? "",
          pricingParam: assignment.pricingParam ?? null,
          state: assignment.state ?? "assigned",
          eventId: assignment.eventId ?? null,
          lastError: assignment.lastError ?? null,
          createdAt: assignment.createdAt,
          updatedAt: assignment.updatedAt ?? assignment.createdAt,
        });
      }),
    updateAssignment: (_organizationId, deviceId, adamId, patch) =>
      Effect.sync(() => {
        const index = state.assignments.findIndex(
          (assignment) => assignment.deviceId === deviceId && assignment.adamId === adamId,
        );

        if (index >= 0)
          state.assignments[index] = {
            ...state.assignments[index]!,
            ...patch,
            updatedAt: patch.updatedAt ?? new Date(),
          };
      }),
  };

  return { store, state };
};

describe("Apps and Books service with a fake store", () => {
  it("syncs assets, assigns a licence and returns it without a database", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          name: "Pages",
          bundleId: "com.apple.Pages",
          totalCount: 5,
          availableCount: 5,
          assignedCount: 0,
          retiredCount: 0,
          pricingParam: "STDQ",
          deviceAssignable: true,
          revocable: true,
        },
      ],
    });

    state.devices.set("device-1", "SERIAL-1");

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

    expect(state.tenant).toMatchObject({ status: "active", appleOrgId: "ORG12345" });

    const synced = await Effect.runPromise(
      syncVppAssets({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(synced).toMatchObject({
      assets: 1,
      totalLicenses: 5,
      availableLicenses: 5,
      assignedLicenses: 0,
    });
    expect(state.catalogue).toHaveLength(1);
    expect(state.assets[0]).toMatchObject({ adamId: "361309726", name: "Pages" });

    const assigned = await Effect.runPromise(
      assignVppLicence({
        store,
        organizationId,
        deviceId: "device-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(assigned).toMatchObject({ serial: "SERIAL-1", eventId: "associate-1" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 4, assignedLicenses: 1 });
    expect(state.assignments[0]).toMatchObject({ state: "assigned", eventId: "associate-1" });

    const released = await Effect.runPromise(
      releaseVppLicence({
        store,
        organizationId,
        deviceId: "device-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(released).toMatchObject({ released: true, eventId: "disassociate-1" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 5, assignedLicenses: 0 });
    expect(state.assignments[0]).toMatchObject({ state: "revoked" });
    expect(calls.some((call) => call.url.includes("/associate"))).toBe(true);
    expect(calls.some((call) => call.url.includes("/disassociate"))).toBe(true);
  });

  it("uses the store to find due tenants on a scheduled sync", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({ assets: [] });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

    state.tenant = {
      ...state.tenant!,
      status: "active",
      lastSyncedAt: null,
    };

    const result = await Effect.runPromise(
      syncScheduledVppAssets({ store, authSecret, config: { fetch: fetchImpl } }),
    );

    expect(result).toEqual({ tenants: 1, synced: 1, failed: 0 });
    expect(state.tenant?.lastSyncedAt).toBeInstanceOf(Date);
  });
});

describe("Apps and Books inventory batching", () => {
  const inventory = (count: number) =>
    Array.from({ length: count }, (_, index) => ({
      adamId: String(1_000_000 + index),
      name: `App ${index}`,
      bundleId: `com.example.app${index}`,
      totalCount: 2,
      availableCount: 2,
      assignedCount: 0,
      retiredCount: 0,
      pricingParam: "STDQ",
      deviceAssignable: true,
      revocable: true,
      productType: "App",
    }));

  const saveToken = (store: VppStore, fetchImpl: typeof globalThis.fetch) =>
    Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

  const runSync = (store: VppStore, fetchImpl: typeof globalThis.fetch) =>
    Effect.runPromise(
      syncVppAssets({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

  it("writes a large catalogue in bounded chunks with its catalogue rows", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({ assets: inventory(250) });

    await saveToken(store, fetchImpl);
    const result = await runSync(store, fetchImpl);

    expect(result).toMatchObject({ assets: 250 });
    expect(state.chunks).toEqual([200, 50]);
    expect(state.assets).toHaveLength(250);
    expect(state.catalogue).toHaveLength(250);
    expect(state.tenant?.syncCheckpoint).toBeNull();
  });

  it("resumes an interrupted sync after the last committed chunk", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({ assets: inventory(250) });

    await saveToken(store, fetchImpl);

    state.failAfterChunks = 1;
    await expect(runSync(store, fetchImpl)).rejects.toThrow();

    expect(state.chunks).toEqual([200]);
    expect(state.tenant?.syncCheckpoint).toEqual(expect.objectContaining({ completed: 1 }));

    state.failAfterChunks = null;
    await runSync(store, fetchImpl);

    expect(state.chunks).toEqual([200, 50]);
    expect(state.assets).toHaveLength(250);
    // The resumed chunk still creates the catalogue entries it is responsible for.
    expect(state.catalogue).toHaveLength(250);
    expect(state.tenant?.syncCheckpoint).toBeNull();
  });

  it("zeroes assets Apple no longer reports without touching the others", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({ assets: inventory(2) });

    await saveToken(store, fetchImpl);
    state.assets.push({
      organizationId,
      adamId: "999",
      name: "Retired",
      bundleId: null,
      totalLicenses: 4,
      availableLicenses: 4,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: null,
      deviceAssignable: true,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    await runSync(store, fetchImpl);

    expect(state.assets.find((asset) => asset.adamId === "999")).toMatchObject({
      totalLicenses: 0,
      availableLicenses: 0,
    });
    expect(state.assets.find((asset) => asset.adamId === "1000000")).toMatchObject({
      totalLicenses: 2,
    });
  });
});
