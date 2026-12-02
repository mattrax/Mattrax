import { Effect } from "effect";
import type { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  assignVppLicence,
  assignVppLicences,
  assignVppUserLicences,
  reconcilePendingVppUserLicences,
  releaseInactiveVppUserLicences,
  releaseOutOfScopeVppUserLicences,
  releaseQueuedVppUserLicences,
  releaseVppLicence,
  releaseVppUserLicence,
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
  VppUserAssignmentRecord,
  VppUserRecord,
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

const makeFetch = (
  options: {
    assets?: Array<Schema.JsonObject>;
    eventStatus?: string;
    eventStatuses?: ReadonlyArray<string>;
    numCompleted?: number;
    failures?: ReadonlyArray<{
      clientUserId?: string;
      errorMessage?: string;
    }>;
    associateFailure?: boolean;
    statusFailure?: boolean;
    assignments?: ReadonlyArray<{ adamId: string; clientUserId?: string }>;
  } = {},
) => {
  let statusIndex = 0;
  const calls: Array<{ url: string; init?: RequestInit }> = [];

  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    calls.push({ url, init });

    if (url.includes("/v2/status")) {
      if (options.statusFailure) return jsonResponse({ errorMessage: "status unavailable" }, 500);
      const statuses = options.eventStatuses ?? [options.eventStatus ?? "COMPLETE"];
      const status = statuses[Math.min(statusIndex++, statuses.length - 1)];
      return jsonResponse({
        eventStatus: status,
        numCompleted: status === "COMPLETE" ? (options.numCompleted ?? 100) : 0,
        failures: options.failures ?? [],
      });
    }

    if (url.includes("/v2/assets/associate")) {
      if (options.associateFailure)
        return jsonResponse({ errorMessage: "associate unavailable" }, 500);
      return jsonResponse({ eventId: "associate-1" });
    }

    if (url.includes("/v2/assets/disassociate")) return jsonResponse({ eventId: "disassociate-1" });

    if (url.includes("/v2/assignments"))
      return jsonResponse({ assignments: options.assignments ?? [], totalPages: 1 });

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
    userAssignments: [] as VppUserAssignmentRecord[],
    devices: new Map<string, string | null>(),
    users: [] as VppUserRecord[],
    userGroupMemberships: [] as Array<{ groupId: string; userId: string }>,
    seatReleases: [] as Array<{
      id: string;
      organizationId: string;
      userId: string | null;
      adamId: string;
      clientUserId: string;
      state: "assigned" | "pending";
      reason: "user-deleted" | "user-merged";
      attempts: number;
      lastError: string | null;
      claimedAt: Date | null;
      releasedAt: Date | null;
      createdAt: Date;
      updatedAt: Date;
    }>,
    failUserAssignmentWrites: false,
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
    findUser: (_organizationId, userId) =>
      Effect.succeed(state.users.find((user) => user.id === userId)),
    findUsers: (_organizationId, userIds) =>
      Effect.succeed(state.users.filter((user) => userIds.includes(user.id))),
    findUserAssignment: (_organizationId, userId, adamId) =>
      Effect.succeed(
        state.userAssignments.find(
          (assignment) => assignment.userId === userId && assignment.adamId === adamId,
        ),
      ),
    listUserAssignments: (_organizationId, adamId) =>
      Effect.succeed(state.userAssignments.filter((assignment) => assignment.adamId === adamId)),
    listInactiveUserAssignments: () =>
      Effect.succeed(
        state.userAssignments.filter(
          (assignment) =>
            assignment.state === "assigned" &&
            state.users.find((user) => user.id === assignment.userId)?.disabled === true,
        ),
      ),
    listPendingUserAssignments: () =>
      Effect.succeed(state.userAssignments.filter((assignment) => assignment.state === "pending")),
    listActiveUserAssignments: () =>
      Effect.succeed(
        state.userAssignments.filter(
          (assignment) => assignment.state === "assigned" || assignment.state === "pending",
        ),
      ),
    listUserGroupMemberships: (_organizationId, userIds) =>
      Effect.succeed(state.userGroupMemberships.filter((row) => userIds.includes(row.userId))),
    reserveUserAsset: (_organizationId, adamId, count) =>
      Effect.sync(() => {
        const index = state.assets.findIndex((entry) => entry.adamId === adamId);
        const asset = state.assets[index];

        if (!asset || asset.availableLicenses < count) return false;

        state.assets[index] = { ...asset, availableLicenses: asset.availableLicenses - count };
        return true;
      }),
    releaseUserAsset: (_organizationId, adamId, count) =>
      Effect.sync(() => {
        const index = state.assets.findIndex((entry) => entry.adamId === adamId);
        const asset = state.assets[index];

        if (asset)
          state.assets[index] = { ...asset, availableLicenses: asset.availableLicenses + count };
      }),
    incrementUserAssetAssigned: (_organizationId, adamId, count) =>
      Effect.sync(() => {
        const index = state.assets.findIndex((entry) => entry.adamId === adamId);
        const asset = state.assets[index];

        if (asset)
          state.assets[index] = {
            ...asset,
            assignedLicenses: asset.assignedLicenses + count,
          };
      }),
    releaseAssignedUserAsset: (_organizationId, adamId, count) =>
      Effect.sync(() => {
        const index = state.assets.findIndex((entry) => entry.adamId === adamId);
        const asset = state.assets[index];

        if (asset)
          state.assets[index] = {
            ...asset,
            availableLicenses: asset.availableLicenses + count,
            assignedLicenses: Math.max(0, asset.assignedLicenses - count),
          };
      }),
    insertUserAssignment: (organizationId, assignment) =>
      Effect.sync(() => {
        if (state.failUserAssignmentWrites) throw new Error("row write failed");
        state.userAssignments.push({
          organizationId,
          userId: assignment.userId,
          adamId: assignment.adamId,
          clientUserId: assignment.clientUserId,
          pricingParam: assignment.pricingParam ?? null,
          scopeGroupIds: assignment.scopeGroupIds ?? null,
          state: assignment.state ?? "assigned",
          eventId: assignment.eventId ?? null,
          lastError: assignment.lastError ?? null,
          createdAt: assignment.createdAt,
          updatedAt: assignment.updatedAt ?? assignment.createdAt,
        });
      }),
    insertUserAssignments: (organizationId, assignments) =>
      Effect.sync(() => {
        for (const assignment of assignments)
          state.userAssignments.push({
            organizationId,
            userId: assignment.userId,
            adamId: assignment.adamId,
            clientUserId: assignment.clientUserId,
            pricingParam: assignment.pricingParam ?? null,
            scopeGroupIds: assignment.scopeGroupIds ?? null,
            state: assignment.state ?? "assigned",
            eventId: assignment.eventId ?? null,
            lastError: assignment.lastError ?? null,
            createdAt: assignment.createdAt,
            updatedAt: assignment.updatedAt ?? assignment.createdAt,
          });
      }),
    updateUserAssignment: (_organizationId, userId, adamId, patch) =>
      Effect.sync(() => {
        const index = state.userAssignments.findIndex(
          (assignment) => assignment.userId === userId && assignment.adamId === adamId,
        );

        if (index >= 0)
          state.userAssignments[index] = {
            ...state.userAssignments[index]!,
            ...patch,
            updatedAt: patch.updatedAt ?? new Date(),
          };
      }),
    claimUserAssignmentRelease: (_organizationId, userId, adamId) =>
      Effect.sync(() => {
        const index = state.userAssignments.findIndex(
          (assignment) =>
            assignment.userId === userId &&
            assignment.adamId === adamId &&
            (assignment.state === "assigned" || assignment.state === "pending"),
        );
        const assignment = state.userAssignments[index];

        if (!assignment) return undefined;

        const previous = assignment.state as "assigned" | "pending";
        state.userAssignments[index] = { ...assignment, state: "releasing" };

        return previous;
      }),
    completeUserAssignmentRelease: (_organizationId, userId, adamId, releaseState, eventId) =>
      Effect.sync(() => {
        const index = state.userAssignments.findIndex(
          (assignment) =>
            assignment.userId === userId &&
            assignment.adamId === adamId &&
            assignment.state === "releasing",
        );

        if (index < 0) return false;

        state.userAssignments[index] = {
          ...state.userAssignments[index]!,
          state: "revoked",
          eventId,
          lastError: null,
        };
        const asset = state.assets.find((entry) => entry.adamId === adamId);

        if (asset)
          state.assets[state.assets.indexOf(asset)] =
            releaseState === "assigned"
              ? {
                  ...asset,
                  availableLicenses: asset.availableLicenses + 1,
                  assignedLicenses: Math.max(0, asset.assignedLicenses - 1),
                }
              : { ...asset, availableLicenses: asset.availableLicenses + 1 };

        return true;
      }),
    failUserAssignmentRelease: (_organizationId, userId, adamId, releaseState, message) =>
      Effect.sync(() => {
        const index = state.userAssignments.findIndex(
          (assignment) => assignment.userId === userId && assignment.adamId === adamId,
        );

        if (index >= 0)
          state.userAssignments[index] = {
            ...state.userAssignments[index]!,
            state: releaseState,
            lastError: message,
          };
      }),
    insertUserSeatReleases: (organizationId, releases) =>
      Effect.sync(() => {
        for (const release of releases)
          if (
            !state.seatReleases.some(
              (row) =>
                row.organizationId === organizationId &&
                row.adamId === release.adamId &&
                row.clientUserId === release.clientUserId &&
                row.releasedAt === null,
            )
          )
            state.seatReleases.push({
              id: `release-${state.seatReleases.length + 1}`,
              organizationId,
              userId: release.userId,
              adamId: release.adamId,
              clientUserId: release.clientUserId,
              state: release.state,
              reason: release.reason,
              attempts: 0,
              lastError: null,
              claimedAt: null,
              releasedAt: null,
              createdAt: release.createdAt,
              updatedAt: release.createdAt,
            });
      }),
    listPendingUserSeatReleases: () =>
      Effect.succeed(state.seatReleases.filter((row) => row.releasedAt === null)),
    claimUserSeatRelease: (_organizationId, id, staleBefore) =>
      Effect.sync(() => {
        const row = state.seatReleases.find((entry) => entry.id === id);

        if (!row || row.releasedAt) return undefined;
        if (row.claimedAt && row.claimedAt.getTime() >= staleBefore.getTime()) return undefined;

        row.claimedAt = new Date();
        return row;
      }),
    completeUserSeatRelease: (_organizationId, id) =>
      Effect.sync(() => {
        const row = state.seatReleases.find((entry) => entry.id === id);

        if (!row || row.releasedAt) return false;

        row.releasedAt = new Date();
        row.claimedAt = null;
        const asset = state.assets.find((entry) => entry.adamId === row.adamId);

        if (asset)
          state.assets[state.assets.indexOf(asset)] =
            row.state === "assigned"
              ? {
                  ...asset,
                  availableLicenses: asset.availableLicenses + 1,
                  assignedLicenses: Math.max(0, asset.assignedLicenses - 1),
                }
              : { ...asset, availableLicenses: asset.availableLicenses + 1 };

        return true;
      }),
    failUserSeatRelease: (_organizationId, id, message) =>
      Effect.sync(() => {
        const row = state.seatReleases.find((entry) => entry.id === id);

        if (row) {
          row.attempts += 1;
          row.lastError = message;
          row.claimedAt = null;
        }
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

  it("does not release a device seat when the serial association fails", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          pricingParam: "STDQ",
          deviceAssignable: true,
          revocable: true,
        },
      ],
      associateFailure: true,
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
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppLicences({
        store,
        organizationId,
        deviceIds: ["device-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(0);
    expect(result.failed).toHaveLength(1);
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
  });

  it("assigns user licences by Apple Account, rejects conflicts and revokes", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          name: "Pages",
          bundleId: "com.apple.Pages",
          totalCount: 2,
          availableCount: 2,
          assignedCount: 0,
          retiredCount: 0,
          pricingParam: "STDQ",
          deviceAssignable: true,
          revocable: true,
        },
      ],
    });

    state.users.push(
      { id: "user-1", email: "alice@example.com", name: "Alice", disabled: false },
      { id: "user-2", email: "bob@example.com", name: "Bob", disabled: false },
      { id: "user-3", email: "disabled@example.com", name: "Disabled", disabled: true },
      { id: "user-4", email: "alice@example.com", name: "Alice duplicate", disabled: false },
    );

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1", "user-2", "user-3", "user-4", "missing"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned.map((entry) => entry.userId).sort()).toEqual(["user-1", "user-2"]);
    expect(result.failed).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ userId: "user-3", message: expect.stringMatching(/disabled/) }),
        expect.objectContaining({
          userId: "user-4",
          message: expect.stringMatching(/already holds a licence/),
        }),
        expect.objectContaining({ userId: "missing", message: expect.stringMatching(/not found/) }),
      ]),
    );
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 2 });
    expect(state.userAssignments).toHaveLength(3);

    // Apple is called with clientUserIds, never serialNumbers, for user seats.
    const associate = calls.find((call) => call.url.includes("/v2/assets/associate"));
    expect(JSON.parse(String(associate?.init?.body))).toEqual({
      assets: [{ adamId: "361309726", pricingParam: "STDQ" }],
      clientUserIds: ["alice@example.com", "bob@example.com"],
    });

    // Re-running is idempotent for already assigned people and does not
    // consume a second seat.
    const again = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );
    expect(again.assigned).toHaveLength(1);
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 2 });

    const released = await Effect.runPromise(
      releaseVppUserLicence({
        store,
        organizationId,
        userId: "user-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );
    expect(released).toMatchObject({ released: true, eventId: "disassociate-1" });
    expect(state.userAssignments.find((row) => row.userId === "user-1")).toMatchObject({
      state: "revoked",
    });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 1 });

    const disassociate = calls.find((call) => call.url.includes("/v2/assets/disassociate"));
    expect(JSON.parse(String(disassociate?.init?.body))).toEqual({
      assets: [{ adamId: "361309726", pricingParam: "STDQ" }],
      clientUserIds: ["alice@example.com"],
    });

    // The row is already revoked, so a sweep or a second operator cannot return
    // the same seat and increment availability twice.
    await expect(
      Effect.runPromise(
        releaseVppUserLicence({
          store,
          organizationId,
          userId: "user-1",
          adamId: "361309726",
          authSecret,
          config: { fetch: fetchImpl },
        }),
      ),
    ).rejects.toMatchObject({ kind: "conflict" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 1 });
  });

  it("does not rewrite a stored Apple Account when the directory email changes", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 2,
          availableCount: 2,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    state.users[0] = { ...state.users[0]!, email: "alice.renamed@example.com" };

    const before = calls.filter((call) => call.url.includes("/associate")).length;
    const again = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(again.assigned[0]?.clientUserId).toBe("alice@example.com");
    expect(state.userAssignments[0]).toMatchObject({ clientUserId: "alice@example.com" });
    expect(calls.filter((call) => call.url.includes("/associate")).length).toBe(before);
  });

  it("allows a revoked Apple Account to be assigned again", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      releaseVppUserLicence({
        store,
        organizationId,
        userId: "user-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    const again = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(again.assigned).toHaveLength(1);
    expect(state.userAssignments[0]).toMatchObject({
      state: "assigned",
      clientUserId: "alice@example.com",
    });
  });

  it("returns the reservation when the assignment row cannot be written", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });
    state.failUserAssignmentWrites = true;

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    await expect(
      Effect.runPromise(
        assignVppUserLicences({
          store,
          organizationId,
          userIds: ["user-1"],
          adamId: "361309726",
          authSecret,
          config: { fetch: fetchImpl },
        }),
      ),
    ).rejects.toThrow();

    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
  });

  it("records two no-email failures without an Apple Account or a collision", async () => {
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
    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 1,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push(
      { id: "user-1", email: " ", name: "No Email 1", disabled: false },
      { id: "user-2", email: "", name: "No Email 2", disabled: false },
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1", "user-2"],
        adamId: "42",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.failed).toHaveLength(2);
    expect(state.userAssignments).toHaveLength(2);
    expect(state.userAssignments.every((row) => row.clientUserId === null)).toBe(true);
  });

  it("polls a pending event until it completes", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatuses: ["PENDING", "COMPLETE"],
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(1);
    expect(calls.filter((call) => call.url.includes("/v2/status"))).toHaveLength(2);
  });

  it("keeps the seat pending after five PENDING polls", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "PENDING",
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(0);
    expect(result.failed).toHaveLength(0);
    expect(result.pending).toHaveLength(1);
    expect(calls.filter((call) => call.url.includes("/v2/status"))).toHaveLength(5);
    expect(state.userAssignments[0]).toMatchObject({ state: "pending", eventId: "associate-1" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 0 });
  });

  it("keeps the seat pending when the event status request fails", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      statusFailure: true,
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.pending).toHaveLength(1);
    expect(result.failed).toHaveLength(0);
    expect(state.userAssignments[0]).toMatchObject({ state: "pending" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 0 });
  });

  it("splits a COMPLETE event with per-account failures", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 2,
          availableCount: 2,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "COMPLETE",
      numCompleted: 1,
      failures: [{ clientUserId: "bob@example.com", errorMessage: "not eligible" }],
    });

    state.users.push(
      { id: "user-1", email: "alice@example.com", name: "Alice", disabled: false },
      { id: "user-2", email: "bob@example.com", name: "Bob", disabled: false },
    );

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1", "user-2"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned.map((entry) => entry.userId)).toEqual(["user-1"]);
    expect(result.failed.map((entry) => entry.userId)).toEqual(["user-2"]);
    expect(state.userAssignments.find((row) => row.userId === "user-1")).toMatchObject({
      state: "assigned",
    });
    expect(state.userAssignments.find((row) => row.userId === "user-2")).toMatchObject({
      state: "failed",
    });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 1 });
  });

  it("leaves a partial COMPLETE event pending", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 2,
          availableCount: 2,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "COMPLETE",
      numCompleted: 1,
    });

    state.users.push(
      { id: "user-1", email: "alice@example.com", name: "Alice", disabled: false },
      { id: "user-2", email: "bob@example.com", name: "Bob", disabled: false },
    );

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1", "user-2"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(0);
    expect(result.pending).toHaveLength(2);
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 0 });
  });

  it("reconciles a pending event when Apple completes it", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 0,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "COMPLETE",
      numCompleted: 1,
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });
    state.assets.push({
      organizationId,
      adamId: "361309726",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: true,
      revocable: true,
      productType: null,
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "361309726",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      state: "pending",
      eventId: "associate-1",
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

    const result = await Effect.runPromise(
      reconcilePendingVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toEqual({ assigned: 1, failed: 0, pending: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "assigned", lastError: null });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 1 });
  });

  it("falls back to the assignment list when the event status cannot be read", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [],
      statusFailure: true,
      assignments: [{ adamId: "361309726", clientUserId: "alice@example.com" }],
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });
    state.assets.push({
      organizationId,
      adamId: "361309726",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: true,
      revocable: true,
      productType: null,
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "361309726",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      state: "pending",
      eventId: "associate-1",
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

    const result = await Effect.runPromise(
      reconcilePendingVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toEqual({ assigned: 1, failed: 0, pending: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "assigned" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 1 });
  });

  it("releases a pending reservation only on a terminal failure", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 0,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "FAILED",
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });
    state.assets.push({
      organizationId,
      adamId: "361309726",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: true,
      revocable: true,
      productType: null,
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "361309726",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      state: "pending",
      eventId: "associate-1",
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

    const result = await Effect.runPromise(
      reconcilePendingVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toEqual({ assigned: 0, failed: 1, pending: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "failed" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
  });

  it("keeps an unrecognised event status pending instead of releasing the seat", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "SOMETHING_NEW",
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(0);
    expect(result.pending).toHaveLength(1);
    expect(result.pending[0]?.eventId).toBe("associate-1");
    expect(state.userAssignments[0]).toMatchObject({
      state: "pending",
      lastError: expect.stringMatching(/unrecognised status/),
    });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 0 });
  });

  it("does not record an assignment when Apple's event status reports failure", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
      eventStatus: "FAILED",
    });

    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(0);
    expect(result.failed[0]).toMatchObject({ message: expect.stringMatching(/rejected/) });
    expect(state.userAssignments[0]).toMatchObject({ state: "failed" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
  });

  it("serialises a concurrent user assign through an atomic reservation", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          retiredCount: 0,
          revocable: true,
          deviceAssignable: true,
        },
      ],
    });

    state.users.push(
      { id: "user-1", email: "alice@example.com", name: "Alice", disabled: false },
      { id: "user-2", email: "bob@example.com", name: "Bob", disabled: false },
    );

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    const [first, second] = await Promise.all([
      Effect.runPromise(
        assignVppUserLicences({
          store,
          organizationId,
          userIds: ["user-1"],
          adamId: "361309726",
          authSecret,
          config: { fetch: fetchImpl },
        }),
      ),
      Effect.runPromise(
        assignVppUserLicences({
          store,
          organizationId,
          userIds: ["user-2"],
          adamId: "361309726",
          authSecret,
          config: { fetch: fetchImpl },
        }),
      ),
    ]);

    expect([...first.assigned, ...second.assigned]).toHaveLength(1);
    expect([...first.failed, ...second.failed]).toHaveLength(1);
    expect(calls.filter((call) => call.url.includes("/v2/assets/associate"))).toHaveLength(1);
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 1 });
  });

  it("refuses a user licence when the pool is empty", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Book",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 1,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "Book",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({ id: "user-1", email: "alice@example.com", name: "Alice", disabled: false });

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned).toHaveLength(0);
    expect(result.failed[0]).toMatchObject({ message: expect.stringMatching(/No VPP licences/) });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 1 });
  });

  it("releases seats held by disabled directory people", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Book",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 1,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "Book",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "leaver",
      email: "leaver@example.com",
      name: "Leaver",
      disabled: true,
    });
    state.userAssignments.push({
      organizationId,
      userId: "leaver",
      adamId: "42",
      clientUserId: "leaver@example.com",
      pricingParam: "STDQ",
      state: "assigned",
      eventId: "old-event",
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    const result = await Effect.runPromise(
      releaseInactiveVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toMatchObject({ released: 1, failed: 0 });
    expect(result.releasedAssignments).toEqual([
      { userId: "leaver", adamId: "42", clientUserId: "leaver@example.com" },
    ]);
    expect(state.userAssignments[0]).toMatchObject({ state: "revoked" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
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

    expect(result).toMatchObject({ tenants: 1, synced: 1, failed: 0 });
    expect(result.releasedUserSeats).toEqual([]);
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

  it("uses an explicit Apple Account instead of the directory email", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({
      assets: [
        {
          adamId: "42",
          name: "Pages",
          totalCount: 1,
          availableCount: 1,
          assignedCount: 0,
          deviceAssignable: false,
          revocable: true,
        },
      ],
    });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );
    state.users.push({
      id: "user-1",
      email: "alice@directory.example",
      name: "Alice",
      disabled: false,
      appleAccount: "alice@managed.example",
    });

    const result = await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned[0]).toMatchObject({
      userId: "user-1",
      clientUserId: "alice@managed.example",
    });
    expect(state.userAssignments[0]).toMatchObject({
      clientUserId: "alice@managed.example",
    });

    const associate = calls.find((call) => call.url.includes("/v2/assets/associate"));
    expect(JSON.parse(String(associate?.init?.body))).toMatchObject({
      clientUserIds: ["alice@managed.example"],
    });
  });

  it("releases a group-scoped seat when the person leaves every granting group", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 1,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "42",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      scopeGroupIds: ["group-1"],
      state: "assigned",
      eventId: null,
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    // The person is no longer a member of the group that granted the seat.
    // The first sweep only marks the observation, so a partial membership page
    // cannot revoke immediately.
    const observation = await Effect.runPromise(
      releaseOutOfScopeVppUserLicences({
        store,
        organizationId,
        authSecret,
        graceMs: 0,
        config: { fetch: fetchImpl },
      }),
    );

    expect(observation).toMatchObject({ released: 0, failed: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "assigned" });

    const released = await Effect.runPromise(
      releaseOutOfScopeVppUserLicences({
        store,
        organizationId,
        authSecret,
        graceMs: 0,
        config: { fetch: fetchImpl },
      }),
    );

    expect(released).toMatchObject({ released: 1, failed: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "revoked" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });

    // A second sweep sees no active row, so the seat is not returned twice.
    const again = await Effect.runPromise(
      releaseOutOfScopeVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(again).toMatchObject({ released: 0, failed: 0 });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
  });

  it("keeps a group-scoped seat while one granting group still contains the person", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 1,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "42",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      scopeGroupIds: ["group-1", "group-2"],
      state: "assigned",
      eventId: null,
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.userGroupMemberships.push({ groupId: "group-2", userId: "user-1" });

    const released = await Effect.runPromise(
      releaseOutOfScopeVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(released).toMatchObject({ released: 0, failed: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "assigned" });
    expect(state.assets[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 1 });
  });

  it("retries a queued seat release after a directory deletion", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 1,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.seatReleases.push({
      id: "release-1",
      organizationId,
      userId: "deleted-user",
      adamId: "42",
      clientUserId: "deleted@example.com",
      state: "assigned",
      reason: "user-deleted",
      attempts: 0,
      lastError: null,
      claimedAt: null,
      releasedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    const result = await Effect.runPromise(
      releaseQueuedVppUserLicences({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toMatchObject({ released: 1, failed: 0 });
    expect(state.seatReleases[0]?.releasedAt).toBeInstanceOf(Date);
    expect(state.assets[0]).toMatchObject({ availableLicenses: 1, assignedLicenses: 0 });
  });

  it("stores Apple's raw availability when a pending reservation already consumed it", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "42",
          name: "Pages",
          totalCount: 5,
          availableCount: 5,
          assignedCount: 0,
          deviceAssignable: false,
          revocable: true,
        },
      ],
    });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "42",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      scopeGroupIds: null,
      state: "pending",
      eventId: "event-1",
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    await Effect.runPromise(
      syncVppAssets({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    expect(state.assets[0]).toMatchObject({ availableLicenses: 5, assignedLicenses: 0 });
  });

  it("unions group scopes so assigning B after A does not forget A", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 1,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        scopeGroupIdsByUser: new Map([["user-1", ["group-a"]]]),
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );
    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        scopeGroupIdsByUser: new Map([["user-1", ["group-b"]]]),
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(state.userAssignments[0]).toMatchObject({
      state: "assigned",
      scopeGroupIds: ["group-a", "group-b"],
    });
  });

  it("clears group scope when the person is assigned directly", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 1,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        scopeGroupIdsByUser: new Map([["user-1", ["group-a"]]]),
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );
    expect(state.userAssignments[0]?.scopeGroupIds).toEqual(["group-a"]);

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        directUserIds: new Set(["user-1"]),
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(state.userAssignments[0]?.scopeGroupIds).toBeNull();
  });

  it("keeps the seat after leaving B when the person still has A", async () => {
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

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 0,
      assignedLicenses: 1,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });
    state.userAssignments.push({
      organizationId,
      userId: "user-1",
      adamId: "42",
      clientUserId: "alice@example.com",
      pricingParam: "STDQ",
      scopeGroupIds: ["group-a", "group-b"],
      state: "assigned",
      eventId: null,
      lastError: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.userGroupMemberships.push({ groupId: "group-a", userId: "user-1" });

    const result = await Effect.runPromise(
      releaseOutOfScopeVppUserLicences({
        store,
        organizationId,
        authSecret,
        graceMs: 0,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toMatchObject({ released: 0, failed: 0 });
    expect(state.userAssignments[0]).toMatchObject({ state: "assigned" });
  });

  it("adds group scope to a pending row without starting another association", async () => {
    const { store, state } = makeFakeVppStore();
    const { fetchImpl, calls } = makeFetch({ eventStatus: "PENDING", assets: [] });

    await Effect.runPromise(
      saveVppToken({
        store,
        organizationId,
        authSecret,
        upload: { content: contentToken() },
        config: { fetch: fetchImpl },
      }),
    );

    state.assets.push({
      organizationId,
      adamId: "42",
      name: "Pages",
      bundleId: null,
      totalLicenses: 1,
      availableLicenses: 1,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: false,
      revocable: true,
      productType: "App",
      supportedPlatforms: null,
      lastSyncedAt: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    state.users.push({
      id: "user-1",
      email: "alice@example.com",
      name: "Alice",
      disabled: false,
    });

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        scopeGroupIdsByUser: new Map([["user-1", ["group-a"]]]),
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );
    expect(state.userAssignments[0]).toMatchObject({ state: "pending" });

    const associatesBefore = calls.filter((call) =>
      call.url.includes("/v2/assets/associate"),
    ).length;

    await Effect.runPromise(
      assignVppUserLicences({
        store,
        organizationId,
        userIds: ["user-1"],
        adamId: "42",
        scopeGroupIdsByUser: new Map([["user-1", ["group-b"]]]),
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(state.userAssignments[0]).toMatchObject({
      state: "pending",
      scopeGroupIds: ["group-a", "group-b"],
    });
    expect(
      calls.filter((call) => call.url.includes("/v2/assets/associate")).length,
    ).toBe(associatesBefore);
  });
});
