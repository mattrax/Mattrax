import { Effect } from "effect";
import type { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { parseAsmRosterCredential, parseAsmApiCredential } from "./asmCredential.js";
import { mapAsmRoster } from "./asmRoster.js";
import {
  appleSchoolManagerInfo,
  clearAsmApiCredential,
  clearAsmRosterCredential,
  saveAsmApiCredential,
  saveAsmRosterCredential,
  syncAsmDevices,
  syncAsmRoster,
  validateAsmSharedIpadSettings,
} from "./asmService.js";
import type { AsmDeviceRecord, AsmStore, AsmTenantRecord } from "./asmStore.js";

const authSecret = "asm-service-secret";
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

const apiCredentialJson = async (overrides: Schema.JsonObject = {}) => ({
  clientId: "SCHOOLAPI.client",
  keyId: "key-1",
  teamId: "SCHOOLAPI.team",
  privateKey: await makePrivateKeyPem(),
  scope: "school.api",
  orgId: "asm-org-1",
  orgName: "Acme School",
  ...overrides,
});

const rosterCredentialJson = (overrides: Record<string, string> = {}) =>
  JSON.stringify({
    clientId: "roster-client",
    clientSecret: "roster-secret",
    refreshToken: "roster-refresh",
    orgId: "asm-org-1",
    orgName: "Acme School",
    ...overrides,
  });

const makeFetch = (
  options: {
    devices?: Array<Schema.JsonObject>;
    users?: Array<Schema.JsonObject>;
    classes?: Array<Schema.JsonObject>;
    rosterStatus?: number;
  } = {},
) => {
  const calls: string[] = [];

  const fetchImpl = (async (input: RequestInfo | URL) => {
    const url = String(input);
    calls.push(url);

    if (url.includes("appleid.apple.com")) 
      return jsonResponse({ access_token: "roster-access-token", expires_in: 3600 });

    if (url.includes("/auth/oauth2/token"))
      return jsonResponse({
        access_token: "apple-access-token",
        token_type: "Bearer",
        expires_in: 3600,
      });

    if (url.includes("/orgDevices")) return jsonResponse({ data: options.devices ?? [] });

    if (url.includes("/rosterapi/v1/organization")) {
      if (options.rosterStatus && options.rosterStatus !== 200)
        return jsonResponse({ errors: [{ detail: "revoked" }] }, options.rosterStatus);

      return jsonResponse({
        id: "asm-org-1",
        name: "Acme School",
        type: "School",
      });
    }

    if (url.includes("/rosterapi/v1/users")) {
      if (options.rosterStatus && options.rosterStatus !== 200)
        return jsonResponse({ errors: [{ detail: "revoked" }] }, options.rosterStatus);

      const page = new URL(url).searchParams.get("pageToken");

      if (!page)
        return jsonResponse({
          users: options.users ?? [],
          nextPageToken: "users-page-2",
          moreToFollow: true,
        });

      return jsonResponse({
        users: [
          {
            id: "user-3",
            givenName: "Grace",
            familyName: "Hopper",
            email: "grace@acme.test",
            roles: ["Instructor"],
          },
        ],
        moreToFollow: false,
      });
    }

    if (url.includes("/rosterapi/v1/classes"))
      return jsonResponse({ classes: options.classes ?? [], moreToFollow: false });

    return jsonResponse({ errors: [{ detail: `Unexpected URL ${url}` }] }, 500);
  }) satisfies typeof globalThis.fetch;

  return { fetchImpl, calls };
};

const makeFakeAsmStore = () => {
  const state = {
    tenant: undefined as AsmTenantRecord | undefined,
    devices: [] as AsmDeviceRecord[],
  };

  const store: AsmStore = {
    loadTenant: () => Effect.succeed(state.tenant),
    insertTenant: (organizationId, patch) =>
      Effect.sync(() => {
        const timestamp = new Date();
        state.tenant = {
          organizationId,
          encryptedApiCredential: null,
          apiCredentialExpiresAt: null,
          appleOrgId: null,
          appleOrgName: null,
          mdmServerId: null,
          profileUuid: null,
          status: "unconfigured",
          lastSyncedAt: null,
          lastError: null,
          encryptedRosterCredential: null,
          rosterAccessTokenExpiresAt: null,
          rosterOrgId: null,
          rosterOrgName: null,
          rosterStatus: "unconfigured",
          rosterLastSyncedAt: null,
          rosterLastAttemptedAt: null,
          rosterLastError: null,
          rosterLastCounts: null,
          educationEnabled: false,
          sharedIpadSettings: null,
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
          asmDeviceId: device.asmDeviceId ?? null,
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
            const deviceId = state.devices.find((device) => device.serial === serial)?.deviceId;

            return deviceId ? ([[serial, deviceId]] as const) : [];
          }),
        ),
      ),
  };

  return { store, state };
};

describe("validateAsmSharedIpadSettings", () => {
  it("rejects temporary-only with guest sessions disabled", async () => {
    const failure = await Effect.runPromise(
      Effect.flip(
        validateAsmSharedIpadSettings({
          temporarySessionOnly: true,
          guestSessionAllowed: false,
        }),
      ),
    );

    expect(failure.message).toContain("requires guest sessions");
  });

  it("preserves resident-user capacity in temporary-only mode", async () => {
    const settings = await Effect.runPromise(
      validateAsmSharedIpadSettings({
        maximumUsers: 20,
        temporarySessionOnly: true,
        guestSessionAllowed: true,
        temporarySessionTimeoutSeconds: 3600,
      }),
    );

    expect(settings).toMatchObject({
      maximumUsers: 20,
      temporarySessionOnly: true,
      guestSessionAllowed: true,
    });
  });
});

describe("Apple School Manager credential parsing", () => {
  it("forces the school API scope on an ASM API account", async () => {
    const credential = await Effect.runPromise(
      parseAsmApiCredential({
        content: JSON.stringify(await apiCredentialJson({ scope: "business.api" })),
      }),
    );

    expect(credential).toMatchObject({ kind: "asm_api", scope: "school.api" });
  });

  it("refuses a legacy DEP token for ASM", async () => {
    const failure = await Effect.runPromise(
      Effect.flip(
        parseAsmApiCredential({
          content: JSON.stringify({ consumerKey: "key", consumerSecret: "secret", orgId: "1" }),
        }),
      ),
    );

    expect(failure.kind).toBe("invalid_token");
  });

  it("requires the Roster OAuth grant's three secrets", async () => {
    const credential = await Effect.runPromise(
      parseAsmRosterCredential({ content: rosterCredentialJson() }),
    );

    expect(credential).toMatchObject({
      kind: "asm_roster",
      clientId: "roster-client",
      orgId: "asm-org-1",
    });

    const failure = await Effect.runPromise(
      Effect.flip(
        parseAsmRosterCredential({
          content: JSON.stringify({ clientId: "only-a-client" }),
        }),
      ),
    );

    expect(failure.kind).toBe("invalid_token");
    expect(failure.message).toContain("refresh token");
  });
});

describe("ASM roster mapping", () => {
  it("deduplicates identifiers and addresses and builds class membership", () => {
    const mapping = mapAsmRoster({
      users: [
        { id: "u1", email: "Ada@Acme.test", givenName: "Ada", familyName: "Lovelace" },
        { id: "u1", email: "ada@acme.test", givenName: "Ada", familyName: "Lovelace" },
        { id: "u2", email: "ada@acme.test", givenName: "Duplicate", familyName: "Email" },
        { id: "u3", email: "", givenName: "No", familyName: "Address" },
      ],
      classes: [
        {
          id: "c1",
          name: "Maths",
          number: "101",
          room: "B2",
          instructorIds: ["u1", "u1"],
          studentIds: ["u2", "u3"],
        },
      ],
    });

    expect(mapping.users).toHaveLength(1);
    expect(mapping.users[0]).toMatchObject({ externalId: "u1", email: "ada@acme.test" });
    expect(mapping.skipped).toBe(1);
    expect(mapping.duplicates).toBe(2);
    expect(mapping.classes[0]?.membershipExternalIds).toEqual(["u1", "u2", "u3"]);
    expect(mapping.classes[0]?.description).toContain("Class 101");
  });
});

describe("ASM service with a fake store", () => {
  it("saves the API account and syncs devices", async () => {
    const { store, state } = makeFakeAsmStore();
    const { fetchImpl } = makeFetch({
      devices: [
        {
          id: "SERIAL-1",
          attributes: {
            serialNumber: "SERIAL-1",
            deviceModel: "iPad Air",
            productFamily: "iPad",
            status: "ASSIGNED",
            updatedDateTime: "2026-01-02T03:04:05Z",
          },
        },
      ],
    });

    await Effect.runPromise(
      saveAsmApiCredential({
        store,
        organizationId,
        authSecret,
        upload: { content: JSON.stringify(await apiCredentialJson()) },
        config: { fetch: fetchImpl },
      }),
    );

    expect(state.tenant).toMatchObject({
      status: "active",
      appleOrgId: "asm-org-1",
      appleOrgName: "Acme School",
    });
    expect(state.tenant?.encryptedApiCredential).not.toContain("PRIVATE KEY");

    const result = await Effect.runPromise(
      syncAsmDevices({ store, organizationId, authSecret, config: { fetch: fetchImpl } }),
    );

    expect(result).toMatchObject({ devices: 1, assigned: 1, unassigned: 0 });
    expect(state.devices[0]).toMatchObject({ serial: "SERIAL-1", os: "iPadOS" });
  });

  it("validates the Roster grant, pages users/classes and applies the mapping", async () => {
    const { store, state } = makeFakeAsmStore();
    const { fetchImpl } = makeFetch({
      users: [
        {
          id: "user-1",
          givenName: "Ada",
          familyName: "Lovelace",
          email: "ada@acme.test",
          roles: ["Student"],
        },
      ],
      classes: [
        {
          id: "class-1",
          displayName: "Maths",
          studentIds: ["user-1", "user-3"],
          instructorIds: ["user-3"],
        },
      ],
    });

    const info = await Effect.runPromise(
      saveAsmRosterCredential({
        store,
        organizationId,
        authSecret,
        upload: { content: rosterCredentialJson() },
        config: { fetch: fetchImpl },
      }),
    );

    expect(info).toMatchObject({
      rosterConfigured: true,
      rosterStatus: "active",
      rosterOrgId: "asm-org-1",
    });

    let applied: unknown;

    const result = await Effect.runPromise(
      syncAsmRoster({
        store,
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
        apply: (_organizationId, mapping) => {
          applied = mapping;
          return Effect.succeed({
            users: mapping.users.length,
            classes: mapping.classes.length,
            changedUsers: 3,
            boundChannels: 1,
          });
        },
      }),
    );

    expect(result).toMatchObject({
      users: 2,
      classes: 1,
      changedUsers: 3,
      boundChannels: 1,
      duplicates: 0,
    });
    expect(applied).toMatchObject({ users: expect.any(Array), classes: expect.any(Array) });
    expect(state.tenant).toMatchObject({
      rosterStatus: "active",
      rosterLastCounts: { users: 2, classes: 1 },
    });
    expect(
      (state.tenant?.rosterLastSyncedAt as Date | null) instanceof Date,
    ).toBe(true);

    const view = await Effect.runPromise(appleSchoolManagerInfo(store, organizationId));
    expect(view).toMatchObject({ configured: true, rosterConfigured: true, rosterStatus: "active" });
  });

  it("retains the tenant row and disables education when clearing the last credential", async () => {
    const { store, state } = makeFakeAsmStore();

    await Effect.runPromise(
      store.insertTenant(organizationId, {
        encryptedRosterCredential: "sealed-roster",
        rosterStatus: "active",
        educationEnabled: true,
        sharedIpadSettings: {
          maximumUsers: 20,
          temporarySessionOnly: false,
          temporarySessionTimeoutSeconds: 3600,
          guestSessionAllowed: false,
          allowIcloud: true,
        },
      }),
    );

    await Effect.runPromise(clearAsmRosterCredential({ store, organizationId }));

    expect(state.tenant).toMatchObject({
      encryptedRosterCredential: null,
      rosterStatus: "unconfigured",
      educationEnabled: false,
      sharedIpadSettings: {
        maximumUsers: 20,
        temporarySessionOnly: false,
        guestSessionAllowed: false,
      },
    });

    await Effect.runPromise(store.updateTenant(organizationId, { encryptedApiCredential: "api" }));
    expect(state.tenant?.educationEnabled).toBe(false);

    await Effect.runPromise(clearAsmApiCredential({ store, organizationId }));
    expect(state.tenant).toBeDefined();
    expect(state.tenant).toMatchObject({
      encryptedApiCredential: null,
      educationEnabled: false,
    });
  });

  it("refuses a roster grant from a different Apple organization", async () => {
    const { store, state } = makeFakeAsmStore();
    const { fetchImpl } = makeFetch();

    await Effect.runPromise(
      saveAsmApiCredential({
        store,
        organizationId,
        authSecret,
        upload: {
          content: JSON.stringify(await apiCredentialJson({ orgId: "different-org" })),
        },
        config: { fetch: fetchImpl },
      }),
    );

    const failure = await Effect.runPromise(
      Effect.flip(
        saveAsmRosterCredential({
          store,
          organizationId,
          authSecret,
          upload: { content: rosterCredentialJson() },
          config: { fetch: fetchImpl },
        }),
      ),
    );

    expect(failure.kind).toBe("conflict");
    expect(state.tenant?.rosterStatus).toBe("error");
    expect(state.tenant?.rosterLastError).toContain("different Apple organization");
  });

  it("records a revoked Roster grant as an error and keeps the previous counts", async () => {
    const { store, state } = makeFakeAsmStore();
    const { fetchImpl } = makeFetch({ rosterStatus: 401 });

    await Effect.runPromise(
      saveAsmRosterCredential({
        store,
        organizationId,
        authSecret,
        upload: { content: rosterCredentialJson() },
        config: { fetch: fetchImpl },
      }).pipe(Effect.ignore),
    );

    // Validation already failed, but simulate a previously successful run.
    state.tenant = {
      ...state.tenant!,
      rosterStatus: "active",
      rosterLastCounts: { users: 4, classes: 2 },
    };

    const failure = await Effect.runPromise(
      Effect.flip(
        syncAsmRoster({
          store,
          organizationId,
          authSecret,
          config: { fetch: fetchImpl },
          apply: () => Effect.succeed({ users: 0, classes: 0 }),
        }),
      ),
    );

    expect(failure).toBeInstanceOf(Error);
    expect(state.tenant?.rosterStatus).toBe("error");
    expect(state.tenant?.rosterLastError).toContain("HTTP 401");
    expect(state.tenant?.rosterLastCounts).toEqual({ users: 4, classes: 2 });
  });
});
