import { Effect } from "effect";
import type { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  assignAppleBusinessManagerDevice,
  saveAppleBusinessManagerToken,
  syncAppleBusinessManagerDevices,
} from "./abmService.js";
import type { AbmDeviceRecord, AbmStore, AbmTenantRecord } from "./abmStore.js";

/**
 * These tests exercise the ABM orchestration against an in-memory store and a
 * mocked Apple HTTP client. Nothing here imports Drizzle, the tenant schema or a
 * database handle: the service only knows the `AbmStore` port.
 */

const authSecret = "abm-service-secret";
const organizationId = "org-1";

const jsonResponse = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

const bytesToBase64 = (bytes: Uint8Array) => {
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return btoa(binary);
};

const makePrivateKeyPem = async (): Promise<string> => {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, [
    "sign",
    "verify",
  ]);
  const pkcs8 = await crypto.subtle.exportKey("pkcs8", pair.privateKey);
  const body = bytesToBase64(new Uint8Array(pkcs8));

  return `-----BEGIN PRIVATE KEY-----\n${body.match(/.{1,64}/g)!.join("\n")}\n-----END PRIVATE KEY-----`;
};

const credentialJson = async (overrides: Schema.JsonObject = {}) => ({
  clientId: "BUSINESSAPI.client",
  keyId: "key-1",
  teamId: "BUSINESSAPI.team",
  privateKey: await makePrivateKeyPem(),
  scope: "business.api",
  orgId: "apple-org-1",
  orgName: "Acme Apple Org",
  ...overrides,
});

const makeFetch = (
  options: {
    devices?: Array<Schema.JsonObject>;
    mdmServerName?: string;
  } = {},
) => {
  const calls: Array<{ url: string; init?: RequestInit }> = [];

  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    calls.push({ url, init });

    if (url.includes("/auth/oauth2/token"))
      return jsonResponse({
        access_token: "apple-access-token",
        token_type: "Bearer",
        expires_in: 3600,
      });

    if (url.includes("/orgDevices")) return jsonResponse({ data: options.devices ?? [] });

    if (url.includes("/mdmServers"))
      return jsonResponse({
        data: [
          {
            id: "mdm-server-1",
            attributes: { serverName: options.mdmServerName ?? "Mattrax Acme", status: "ACTIVE" },
          },
        ],
      });

    if (url.includes("/orgDeviceActivities"))
      return jsonResponse({
        data: { id: "activity-1", attributes: { status: "IN_PROGRESS" } },
      });

    return jsonResponse({ errors: [{ detail: `Unexpected URL ${url}` }] }, 500);
  }) satisfies typeof globalThis.fetch;

  return { fetchImpl, calls };
};

const makeFakeAbmStore = () => {
  const state = {
    tenant: undefined as AbmTenantRecord | undefined,
    devices: [] as AbmDeviceRecord[],
    deviceIds: new Map<string, string>(),
    /** Row counts of each chunk written, so tests can assert batching. */
    chunks: [] as number[],
    /** Fail every chunk write once this many chunks have been written. */
    failAfterChunks: null as number | null,
  };

  const store: AbmStore = {
    loadTenant: () => Effect.succeed(state.tenant),
    insertTenant: (organizationId, patch) =>
      Effect.sync(() => {
        const timestamp = new Date();
        state.tenant = {
          organizationId,
          credentialType: "abm_api",
          encryptedToken: "",
          tokenExpiry: null,
          appleOrgId: null,
          appleOrgName: null,
          mdmServerId: null,
          profileUuid: null,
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
        state.devices = [];
      }),
    listDevices: () => Effect.succeed(state.devices),
    findDevice: (_organizationId, serial) =>
      Effect.succeed(state.devices.find((device) => device.serial === serial)),
    insertDevice: (organizationId, device) =>
      Effect.sync(() => {
        state.devices.push({
          organizationId,
          serial: device.serial,
          abmDeviceId: device.abmDeviceId ?? null,
          model: device.model ?? null,
          deviceFamily: device.deviceFamily ?? null,
          os: device.os ?? null,
          profileStatus: device.profileStatus ?? "unknown",
          assignedProfileUuid: device.assignedProfileUuid ?? null,
          enrollmentState: device.enrollmentState ?? "UNASSIGNED",
          assignedServerId: device.assignedServerId ?? null,
          deviceId: device.deviceId ?? null,
          lastSeenAt: device.lastSeenAt ?? null,
          raw: device.raw ?? null,
          createdAt: device.createdAt,
          updatedAt: device.updatedAt ?? device.createdAt,
        });
      }),
    updateDevice: (_organizationId, serial, patch) =>
      Effect.sync(() => {
        const index = state.devices.findIndex((device) => device.serial === serial);

        if (index >= 0)
          state.devices[index] = {
            ...state.devices[index]!,
            ...patch,
            updatedAt: patch.updatedAt ?? new Date(),
          };
      }),
    // Mirrors MySQL's INSERT ... ON DUPLICATE KEY UPDATE on (organization, serial):
    // the existing row keeps createdAt and takes the incoming values.
    writeDeviceChunk: (_organizationId, devices, checkpoint) =>
      Effect.gen(function* () {
        if (state.failAfterChunks !== null && state.chunks.length >= state.failAfterChunks)
          return yield* Effect.fail(new Error("simulated chunk write failure"));

        state.chunks.push(devices.length);

        for (const device of devices) {
          const existing = state.devices.find((row) => row.serial === device.serial);

          const row: AbmDeviceRecord = {
            organizationId,
            serial: device.serial,
            abmDeviceId: device.abmDeviceId ?? null,
            model: device.model ?? null,
            deviceFamily: device.deviceFamily ?? null,
            os: device.os ?? null,
            profileStatus: device.profileStatus ?? "unknown",
            assignedProfileUuid: device.assignedProfileUuid ?? null,
            enrollmentState: device.enrollmentState ?? "UNASSIGNED",
            assignedServerId: device.assignedServerId ?? null,
            deviceId: device.deviceId ?? null,
            lastSeenAt: device.lastSeenAt ?? null,
            raw: device.raw ?? null,
            createdAt: existing?.createdAt ?? device.createdAt,
            updatedAt: device.updatedAt ?? device.createdAt,
          };

          if (existing) state.devices[state.devices.indexOf(existing)] = row;
          else state.devices.push(row);
        }

        if (state.tenant) state.tenant = { ...state.tenant, syncCheckpoint: checkpoint };
      }),
    markDevicesRemoved: (_organizationId, serials) =>
      Effect.sync(() => {
        const removed = new Set(serials);

        state.devices = state.devices.map((device) =>
          removed.has(device.serial) && device.enrollmentState !== "REMOVED"
            ? {
                ...device,
                profileStatus: "removed",
                enrollmentState: "REMOVED",
                assignedProfileUuid: null,
              }
            : device,
        );
      }),
    deviceIdsBySerial: (_organizationId, serials) =>
      Effect.succeed(
        new Map(
          serials.flatMap((serial) => {
            const deviceId = state.deviceIds.get(serial);

            return deviceId ? ([[serial, deviceId]] as const) : [];
          }),
        ),
      ),
  };

  return { store, state };
};

describe("ABM service with a fake store", () => {
  it("saves a credential and syncs Apple devices without a database", async () => {
    const { store, state } = makeFakeAbmStore();
    const { fetchImpl } = makeFetch({
      devices: [
        {
          id: "SERIAL-1",
          attributes: {
            serialNumber: "SERIAL-1",
            deviceModel: "MacBook Pro",
            productFamily: "Mac",
            status: "ASSIGNED",
            updatedDateTime: "2026-01-02T03:04:05Z",
          },
        },
        {
          id: "SERIAL-2",
          attributes: { serialNumber: "SERIAL-2", productFamily: "iPad", status: "UNASSIGNED" },
        },
      ],
    });

    state.deviceIds.set("SERIAL-1", "device-1");
    state.devices.push({
      organizationId,
      serial: "SERIAL-REMOVED",
      abmDeviceId: null,
      model: null,
      deviceFamily: null,
      os: null,
      profileStatus: "unassigned",
      assignedProfileUuid: null,
      enrollmentState: "UNASSIGNED",
      assignedServerId: null,
      deviceId: null,
      lastSeenAt: null,
      raw: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    await Effect.runPromise(
      saveAppleBusinessManagerToken({
        store,
        organizationId,
        authSecret,
        upload: { content: JSON.stringify(await credentialJson()) },
        config: { fetch: fetchImpl },
      }),
    );

    expect(state.tenant).toMatchObject({ status: "active", appleOrgId: "apple-org-1" });
    expect(state.tenant?.encryptedToken).not.toContain("PRIVATE KEY");

    const result = await Effect.runPromise(
      syncAppleBusinessManagerDevices({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toMatchObject({ devices: 2, assigned: 1, unassigned: 1, removed: 1 });

    expect(state.devices.find((device) => device.serial === "SERIAL-1")).toMatchObject({
      deviceId: "device-1",
      os: "macOS",
      enrollmentState: "ASSIGNED",
      profileStatus: "assigned",
    });
    expect(state.devices.find((device) => device.serial === "SERIAL-2")).toMatchObject({
      os: "iPadOS",
      enrollmentState: "UNASSIGNED",
    });
    expect(state.devices.find((device) => device.serial === "SERIAL-REMOVED")).toMatchObject({
      enrollmentState: "REMOVED",
      profileStatus: "removed",
    });
    expect(state.tenant).toMatchObject({ status: "active" });
  });

  it("assigns a synced device through the fake store", async () => {
    const { store, state } = makeFakeAbmStore();
    const { fetchImpl } = makeFetch({ devices: [] });

    await Effect.runPromise(
      saveAppleBusinessManagerToken({
        store,
        organizationId,
        authSecret,
        upload: { content: JSON.stringify(await credentialJson()) },
        config: { fetch: fetchImpl },
      }),
    );

    state.devices.push({
      organizationId,
      serial: "SERIAL-1",
      abmDeviceId: "SERIAL-1",
      model: null,
      deviceFamily: null,
      os: null,
      profileStatus: "unassigned",
      assignedProfileUuid: null,
      enrollmentState: "UNASSIGNED",
      assignedServerId: null,
      deviceId: null,
      lastSeenAt: null,
      raw: null,
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    const result = await Effect.runPromise(
      assignAppleBusinessManagerDevice({
        store,
        organizationId,
        serial: "SERIAL-1",
        authSecret,
        serverName: "Mattrax Acme",
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toMatchObject({ serial: "SERIAL-1", mdmServerId: "mdm-server-1" });
    expect(state.tenant?.mdmServerId).toBe("mdm-server-1");
    expect(state.devices[0]).toMatchObject({
      enrollmentState: "ASSIGNED",
      assignedServerId: "mdm-server-1",
    });
  });
});

describe("ABM inventory batching", () => {
  const inventory = (count: number) =>
    Array.from({ length: count }, (_, index) => ({
      id: `SERIAL-${index}`,
      attributes: {
        serialNumber: `SERIAL-${String(index).padStart(3, "0")}`,
        productFamily: "Mac",
        status: "ASSIGNED",
      },
    }));

  const runSync = (store: AbmStore, fetchImpl: typeof globalThis.fetch) =>
    Effect.runPromise(
      syncAppleBusinessManagerDevices({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

  const saveToken = async (store: AbmStore, fetchImpl: typeof globalThis.fetch) => {
    await Effect.runPromise(
      saveAppleBusinessManagerToken({
        store,
        organizationId,
        authSecret,
        upload: { content: JSON.stringify(await credentialJson()) },
        config: { fetch: fetchImpl },
      }),
    );
  };

  it("writes a large inventory in bounded chunks", async () => {
    const { store, state } = makeFakeAbmStore();
    const { fetchImpl } = makeFetch({ devices: inventory(450) });

    await saveToken(store, fetchImpl);
    const result = await runSync(store, fetchImpl);

    expect(result).toMatchObject({ devices: 450, assigned: 450 });
    expect(state.chunks).toEqual([200, 200, 50]);
    expect(state.devices).toHaveLength(450);
    expect(state.tenant?.syncCheckpoint).toBeNull();
  });

  it("resumes an interrupted sync after the last committed chunk", async () => {
    const { store, state } = makeFakeAbmStore();
    const { fetchImpl } = makeFetch({ devices: inventory(450) });

    await saveToken(store, fetchImpl);

    state.failAfterChunks = 1;
    await expect(runSync(store, fetchImpl)).rejects.toThrow();

    expect(state.chunks).toEqual([200]);
    expect(state.tenant?.syncCheckpoint).toEqual(expect.objectContaining({ completed: 1 }));

    state.failAfterChunks = null;
    const result = await runSync(store, fetchImpl);

    expect(result).toMatchObject({ devices: 450 });
    // The resumed run writes only the chunks the failed run had not reached.
    expect(state.chunks).toEqual([200, 200, 50]);
    expect(state.devices).toHaveLength(450);
    expect(state.tenant?.syncCheckpoint).toBeNull();
  });

  it("restarts when the inventory changed between attempts", async () => {
    const { store, state } = makeFakeAbmStore();
    const first = makeFetch({ devices: inventory(450) });

    await saveToken(store, first.fetchImpl);

    state.failAfterChunks = 1;
    await expect(runSync(store, first.fetchImpl)).rejects.toThrow();
    expect(state.chunks).toEqual([200]);

    // One device left the organisation, so the chunks are no longer aligned
    // with the checkpoint and the whole inventory is written again.
    state.failAfterChunks = null;
    const second = makeFetch({ devices: inventory(450).slice(1) });
    await runSync(store, second.fetchImpl);

    expect(state.chunks).toEqual([200, 200, 200, 49]);
    // The device that left is kept as a removed row, so the history survives.
    expect(state.devices).toHaveLength(450);
    expect(state.devices.filter((device) => device.enrollmentState === "REMOVED")).toHaveLength(1);
  });

  it("marks devices Apple no longer reports as removed in one set", async () => {
    const { store, state } = makeFakeAbmStore();
    const { fetchImpl } = makeFetch({ devices: inventory(3) });

    await saveToken(store, fetchImpl);
    state.devices.push(
      ...Array.from({ length: 4 }, (_, index) => ({
        organizationId,
        serial: `STALE-${index}`,
        abmDeviceId: null,
        model: null,
        deviceFamily: null,
        os: null,
        profileStatus: "assigned" as const,
        assignedProfileUuid: null,
        enrollmentState: "ASSIGNED" as const,
        assignedServerId: null,
        deviceId: null,
        lastSeenAt: null,
        raw: null,
        createdAt: new Date(),
        updatedAt: new Date(),
      })),
    );

    const result = await runSync(store, fetchImpl);

    expect(result).toMatchObject({ devices: 3, removed: 4 });
    expect(state.devices.filter((device) => device.profileStatus === "removed")).toHaveLength(4);
  });
});
