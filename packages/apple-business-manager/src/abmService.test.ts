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
