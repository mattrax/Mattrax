import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import type { Schema } from "effect";
import { serializePlist } from "@mattrax/plist";
import {
  assignVppLicence,
  assignVppLicences,
  openVppToken,
  parseVppTokenUpload,
  releaseVppLicence,
  saveVppToken,
  sealVppToken,
  syncScheduledVppAssets,
  syncVppAssets,
  vppInfo,
} from "@mattrax/apple-business-manager";
import { makeDb, runEffect } from "./helpers.js";
import { makeVppStore } from "../src/Apple/vppStore.ts";

const authSecret = "vpp-test-secret";

const organizationId = "org-1";

const otherOrganizationId = "org-2";

const contentToken = (overrides: Schema.JsonObject = {}) =>
  btoa(
    JSON.stringify({
      token: "vpp-org-token",
      expDate: "2030-11-08T22:33:22+0000",
      orgName: "ORG12345",
      ...overrides,
    }),
  );

const jsonResponse = (body: Schema.Json, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

const makeFetch = (
  options: {
    assets?: Array<Schema.JsonObject>;
    assetsPage?: Schema.Json;
    tokenStatus?: number;
  } = {},
) => {
  const calls: Array<{ url: string; init?: RequestInit }> = [];

  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    calls.push({ url, init });

    if (options.tokenStatus && options.tokenStatus !== 200)
      return jsonResponse(
        { errorMessage: "Invalid token", errorNumber: 9601 },
        options.tokenStatus,
      );

    if (url.includes("/v2/assets/associate")) return jsonResponse({ eventId: "associate-event-1" });

    if (url.includes("/v2/assets/disassociate"))
      return jsonResponse({ eventId: "disassociate-event-1" });

    if (url.includes("/v2/assets")) {
      if (options.assetsPage !== undefined) return jsonResponse(options.assetsPage);

      return jsonResponse({
        assets: options.assets ?? [],
        currentPageIndex: 0,
        totalPages: 1,
      });
    }

    return jsonResponse({ errorMessage: `Unexpected URL ${url}` }, 500);
  }) satisfies typeof globalThis.fetch;

  return { fetchImpl, calls };
};

const makeDbWithTenant = () => {
  const db = makeDb();
  const now = new Date();

  for (const id of [organizationId, otherOrganizationId]) {
    db.store.organization.push({
      id,
      name: id,
      slug: id,
      createdAt: now,
      updatedAt: now,
    });
  }

  db.store.device.push(
    {
      id: "device-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "Mac 1",
      serial: "SERIAL-1",
      enrolledAt: now,
      lastSeenAt: now,
    },
    {
      id: "device-other",
      organizationId: otherOrganizationId,
      proto: "apple",
      status: "enrolled",
      name: "Other Mac",
      serial: "OTHER-SERIAL",
      enrolledAt: now,
      lastSeenAt: now,
    },
  );

  return db;
};

const saveToken = async (db: any, fetchImpl: typeof fetch) =>
  runEffect(
    saveVppToken({
      store: makeVppStore(db),
      organizationId,
      authSecret,
      upload: { content: contentToken() },
      config: { fetch: fetchImpl },
    }),
  );

const seedAsset = (db: ReturnType<typeof makeDb>, overrides: Schema.JsonObject = {}) => {
  const now = new Date();
  db.store.vpp_asset.push({
    organizationId,
    adamId: "361309726",
    name: "Pages",
    bundleId: "com.apple.Pages",
    totalLicenses: 5,
    availableLicenses: 5,
    assignedLicenses: 0,
    retiredLicenses: 0,
    pricingParam: "STDQ",
    deviceAssignable: true,
    revocable: true,
    lastSyncedAt: now,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  });
};

describe("Apps and Books tokens", () => {
  it("parses the base64 sToken and rejects expired tokens", async () => {
    const parsed = await runEffect(parseVppTokenUpload({ content: contentToken() }));
    expect(parsed).toMatchObject({ tokenId: "vpp-org-token", orgName: "ORG12345" });
    expect(parsed.expiresAt.getUTCFullYear()).toBe(2030);

    await expect(
      Effect.runPromise(
        Effect.flip(
          parseVppTokenUpload({
            content: contentToken({ expDate: "2000-01-01T00:00:00+0000" }),
          }),
        ),
      ),
    ).resolves.toMatchObject({ kind: "expired" });
  });

  it("accepts plist date values and normalizes them into the content token", async () => {
    const expiresAt = new Date("2030-11-08T22:33:22.000Z");
    const plist = await Effect.runPromise(
      serializePlist({
        token: "vpp-org-token",
        expDate: expiresAt,
        orgName: "ORG12345",
      }),
    );

    const parsed = await runEffect(parseVppTokenUpload({ content: plist }));
    const decoded = JSON.parse(atob(parsed.contentToken));

    expect(parsed).toMatchObject({ tokenId: "vpp-org-token", orgName: "ORG12345", expiresAt });
    expect(decoded.expDate).toBe(expiresAt.toISOString());
  });

  it("seals the content token and never exposes it in info", async () => {
    const token = await runEffect(parseVppTokenUpload({ content: contentToken() }));
    const sealed = await sealVppToken(authSecret, token);
    expect(sealed).not.toContain("ORG12345");
    const opened = await runEffect(openVppToken(authSecret, sealed));
    expect(opened.contentToken).toBe(contentToken());
    await expect(
      Effect.runPromise(Effect.flip(openVppToken("wrong", sealed))),
    ).resolves.toMatchObject({ kind: "invalid_token" });
  });

  it("fails closed when unconfigured and records Apple rejection", async () => {
    const db = makeDbWithTenant();
    await expect(runEffect(vppInfo(makeVppStore(db), organizationId))).resolves.toMatchObject({
      configured: false,
      status: "unconfigured",
    });
    const { fetchImpl } = makeFetch({ tokenStatus: 401 });
    await expect(saveToken(db, fetchImpl)).rejects.toMatchObject({ kind: "unauthorized" });
    expect(db.store.vpp_token[0]).toMatchObject({ status: "error" });
  });
});

describe("Apps and Books asset sync and licences", () => {
  it("syncs assets and keeps tenant rows separate", async () => {
    const db = makeDbWithTenant();

    const { fetchImpl } = makeFetch({
      assets: [
        {
          adamId: "361309726",
          totalCount: 10,
          availableCount: 8,
          assignedCount: 2,
          retiredCount: 0,
          pricingParam: "STDQ",
          deviceAssignable: true,
          revocable: true,
          productType: "App",
          supportedPlatforms: ["iOS", "macOS"],
        },
      ],
    });

    await saveToken(db, fetchImpl);

    const result = await runEffect(
      syncVppAssets({
        store: makeVppStore(db),
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
        appMetadata: new Map([["361309726", { name: "Pages", bundleId: "com.apple.Pages" }]]),
      }),
    );

    expect(result).toMatchObject({
      assets: 1,
      totalLicenses: 10,
      availableLicenses: 8,
      assignedLicenses: 2,
    });
    expect(db.store.vpp_asset[0]).toMatchObject({
      organizationId,
      adamId: "361309726",
      name: "Pages",
      bundleId: "com.apple.Pages",
    });
    expect(db.store.vpp_asset).toHaveLength(1);
    expect(
      db.store.vpp_asset.some(
        (row: { organizationId: string }) => row.organizationId === otherOrganizationId,
      ),
    ).toBe(false);
  });

  it("does not zero licence pools when Apple returns a malformed page", async () => {
    const db = makeDbWithTenant();
    const valid = makeFetch();
    await saveToken(db, valid.fetchImpl);
    seedAsset(db);

    const malformed = makeFetch({ assetsPage: { totalPages: 1 } });

    await expect(
      runEffect(
        syncVppAssets({
          store: makeVppStore(db),
          organizationId,
          authSecret,
          config: { fetch: malformed.fetchImpl },
        }),
      ),
    ).rejects.toMatchObject({ kind: "invalid_response" });
    expect(db.store.vpp_asset[0]).toMatchObject({
      totalLicenses: 5,
      availableLicenses: 5,
      assignedLicenses: 0,
    });
  });

  it("consumes a licence, records the assignment and is idempotent", async () => {
    const db = makeDbWithTenant();
    const { fetchImpl, calls } = makeFetch();
    await saveToken(db, fetchImpl);
    seedAsset(db);

    const first = await runEffect(
      assignVppLicence({
        store: makeVppStore(db),
        organizationId,
        deviceId: "device-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(first).toMatchObject({ serial: "SERIAL-1", eventId: "associate-event-1" });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 4, assignedLicenses: 1 });
    expect(db.store.device_vpp_assignment[0]).toMatchObject({
      organizationId,
      deviceId: "device-1",
      adamId: "361309726",
      state: "assigned",
    });

    const second = await runEffect(
      assignVppLicence({
        store: makeVppStore(db),
        organizationId,
        deviceId: "device-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(second).toMatchObject({ serial: "SERIAL-1" });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 4, assignedLicenses: 1 });
    expect(calls.filter((call) => call.url.includes("/associate"))).toHaveLength(1);
  });

  it("fails closed when no licence is available and records the failed attempt", async () => {
    const db = makeDbWithTenant();
    const { fetchImpl } = makeFetch();
    await saveToken(db, fetchImpl);
    seedAsset(db, { availableLicenses: 0, assignedLicenses: 5 });

    await expect(
      runEffect(
        assignVppLicence({
          store: makeVppStore(db),
          organizationId,
          deviceId: "device-1",
          adamId: "361309726",
          authSecret,
          config: { fetch: fetchImpl },
        }),
      ),
    ).rejects.toMatchObject({ kind: "no_license" });
    expect(db.store.device_vpp_assignment[0]).toMatchObject({ state: "failed" });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 5 });
  });

  it("assigns a fan-out with one Apple call and one pool update", async () => {
    const db = makeDbWithTenant();
    const { fetchImpl, calls } = makeFetch();
    await saveToken(db, fetchImpl);
    seedAsset(db);

    for (const index of [2, 3]) {
      db.store.device.push({
        id: `device-${index}`,
        organizationId,
        proto: "apple",
        status: "enrolled",
        name: `Mac ${index}`,
        serial: `SERIAL-${index}`,
        enrolledAt: new Date(),
        lastSeenAt: new Date(),
      });
    }

    const result = await runEffect(
      assignVppLicences({
        store: makeVppStore(db),
        organizationId,
        deviceIds: ["device-1", "device-2", "device-3"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.failed).toEqual([]);
    expect(result.assigned.map((entry) => entry.serial)).toEqual([
      "SERIAL-1",
      "SERIAL-2",
      "SERIAL-3",
    ]);

    const associateCalls = calls.filter((call) => call.url.includes("/associate"));

    expect(associateCalls).toHaveLength(1);
    expect(JSON.parse(String(associateCalls[0]!.init?.body))).toMatchObject({
      serialNumbers: ["SERIAL-1", "SERIAL-2", "SERIAL-3"],
    });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 2, assignedLicenses: 3 });
    expect(db.store.device_vpp_assignment).toHaveLength(3);

    // A second pass is idempotent: already-assigned rows consume nothing.
    await runEffect(
      assignVppLicences({
        store: makeVppStore(db),
        organizationId,
        deviceIds: ["device-1", "device-2", "device-3"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(calls.filter((call) => call.url.includes("/associate"))).toHaveLength(1);
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 2, assignedLicenses: 3 });
    expect(db.store.device_vpp_assignment).toHaveLength(3);
  });

  it("reports the devices a short licence pool could not cover", async () => {
    const db = makeDbWithTenant();
    const { fetchImpl } = makeFetch();
    await saveToken(db, fetchImpl);
    seedAsset(db, { availableLicenses: 1, assignedLicenses: 0 });

    db.store.device.push({
      id: "device-2",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "Mac 2",
      serial: "SERIAL-2",
      enrolledAt: new Date(),
      lastSeenAt: new Date(),
    });

    const result = await runEffect(
      assignVppLicences({
        store: makeVppStore(db),
        organizationId,
        deviceIds: ["device-1", "device-2"],
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result.assigned.map((entry) => entry.deviceId)).toEqual(["device-1"]);
    expect(result.failed).toEqual([
      expect.objectContaining({
        deviceId: "device-2",
        message: expect.stringMatching(/No VPP licences/),
      }),
    ]);
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 0, assignedLicenses: 1 });
    expect(
      db.store.device_vpp_assignment.find((row: any) => row.deviceId === "device-2"),
    ).toMatchObject({ state: "failed" });
  });

  it("releases a revocable licence and returns it to the pool", async () => {
    const db = makeDbWithTenant();
    const { fetchImpl, calls } = makeFetch();
    await saveToken(db, fetchImpl);
    seedAsset(db);
    await runEffect(
      assignVppLicence({
        store: makeVppStore(db),
        organizationId,
        deviceId: "device-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    const result = await runEffect(
      releaseVppLicence({
        store: makeVppStore(db),
        organizationId,
        deviceId: "device-1",
        adamId: "361309726",
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    expect(result).toMatchObject({ released: true, eventId: "disassociate-event-1" });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 5, assignedLicenses: 0 });
    expect(db.store.device_vpp_assignment[0]).toMatchObject({ state: "revoked" });
    expect(calls.some((call) => call.url.includes("/disassociate"))).toBe(true);
  });

  it("does not let a tenant assign a licence to another tenant's device", async () => {
    const db = makeDbWithTenant();
    const { fetchImpl } = makeFetch();
    await saveToken(db, fetchImpl);
    seedAsset(db);
    await expect(
      runEffect(
        assignVppLicence({
          store: makeVppStore(db),
          organizationId,
          deviceId: "device-other",
          adamId: "361309726",
          authSecret,
          config: { fetch: fetchImpl },
        }),
      ),
    ).rejects.toMatchObject({ kind: "not_found" });
  });

  it("creates and updates application catalogue rows from synced purchases", async () => {
    const db = makeDbWithTenant();

    const assets = [
      {
        adamId: "361309726",
        name: "Pages",
        bundleId: "com.apple.Pages",
        totalCount: 5,
        availableCount: 4,
        assignedCount: 1,
        retiredCount: 0,
        deviceAssignable: true,
        revocable: true,
      },
    ];

    const { fetchImpl } = makeFetch({ assets });
    await saveToken(db, fetchImpl);

    await runEffect(
      syncVppAssets({
        store: makeVppStore(db),
        organizationId,
        authSecret,
        config: { fetch: fetchImpl },
      }),
    );

    const [application] = db.store.application;
    expect(application).toMatchObject({
      organizationId,
      platform: "apple",
      source: "store",
      storeId: "361309726",
      bundleId: "com.apple.Pages",
      name: "Pages",
    });

    // A later sync updates the catalogue metadata without creating a duplicate.
    const renamed = makeFetch({
      assets: [{ ...assets[0], name: "Pages (Updated)" }],
    });

    await runEffect(
      syncVppAssets({
        store: makeVppStore(db),
        organizationId,
        authSecret,
        config: { fetch: renamed.fetchImpl },
      }),
    );

    expect(db.store.application).toHaveLength(1);
    expect(db.store.application[0]).toMatchObject({ name: "Pages (Updated)" });
  });

  it("syncs due Apps and Books tokens on a schedule", async () => {
    const db = makeDbWithTenant();

    const assets = [
      {
        adamId: "361309726",
        name: "Pages",
        bundleId: "com.apple.Pages",
        totalCount: 5,
        availableCount: 5,
        assignedCount: 0,
        retiredCount: 0,
        deviceAssignable: true,
        revocable: true,
      },
    ];

    const { fetchImpl } = makeFetch({ assets });
    await saveToken(db, fetchImpl);

    const first = await runEffect(
      syncScheduledVppAssets({ store: makeVppStore(db), authSecret, config: { fetch: fetchImpl } }),
    );

    expect(first).toMatchObject({ tenants: 1, synced: 1, failed: 0 });
    expect(first.releasedUserSeats).toEqual([]);
    expect(db.store.application).toHaveLength(1);

    // A token synced moments ago is not due again.
    const second = await runEffect(
      syncScheduledVppAssets({ store: makeVppStore(db), authSecret, config: { fetch: fetchImpl } }),
    );

    expect(second).toMatchObject({ tenants: 0, synced: 0, failed: 0 });

    // With the interval elapsed it runs again.
    const third = await runEffect(
      syncScheduledVppAssets({
        store: makeVppStore(db),
        authSecret,
        config: { fetch: fetchImpl },
        intervalMs: -1,
      }),
    );

    expect(third.synced).toBe(1);
  });

  it("skips the scheduled sync when the deployment has no secret", async () => {
    const db = makeDbWithTenant();

    await expect(runEffect(syncScheduledVppAssets({ store: makeVppStore(db) }))).resolves.toEqual({
      tenants: 0,
      synced: 0,
      releasedUserSeats: [],
      failed: 0,
    });
  });

  it("upserts an asset chunk, its catalogue rows and the checkpoint together", async () => {
    const db = makeDbWithTenant();
    const store = makeVppStore(db);
    const createdAt = new Date("2026-01-01T00:00:00.000Z");

    await runEffect(store.insertTenant(organizationId, { encryptedToken: "sealed" }));

    db.store.vpp_asset.push({
      organizationId,
      adamId: "111",
      name: "Old name",
      totalLicenses: 1,
      createdAt,
    });

    await runEffect(
      store.writeAssetChunk(
        organizationId,
        {
          assets: [
            {
              adamId: "111",
              createdAt: new Date("2026-06-01T00:00:00.000Z"),
              name: "Pages",
              bundleId: "com.apple.Pages",
              totalLicenses: 5,
              availableLicenses: 5,
              assignedLicenses: 0,
              retiredLicenses: 0,
              deviceAssignable: true,
              revocable: true,
            },
            {
              adamId: "222",
              createdAt: new Date("2026-06-01T00:00:00.000Z"),
              name: "Numbers",
              totalLicenses: 2,
              availableLicenses: 2,
            },
          ],
          catalogue: [
            {
              name: "Numbers",
              bundleId: "com.apple.Numbers",
              storeId: "222",
              platform: "apple",
              source: "store",
              version: null,
              manifestUrl: null,
              fileName: null,
              contentType: null,
              size: null,
              sha256: null,
              r2Key: null,
              notes: "Synced from Apple Apps and Books",
            },
          ],
        },
        { fingerprint: "fingerprint-1", completed: 1 },
      ),
    );

    expect(db.store.vpp_asset).toHaveLength(2);
    expect(db.store.vpp_asset[0]).toMatchObject({
      adamId: "111",
      name: "Pages",
      totalLicenses: 5,
      createdAt,
    });
    expect(db.store.application).toHaveLength(1);
    expect(db.store.application[0]).toMatchObject({ storeId: "222", source: "store" });

    const tenant = await runEffect(store.loadTenant(organizationId));
    expect(tenant?.syncCheckpoint).toEqual({ fingerprint: "fingerprint-1", completed: 1 });
  });

  it("zeroes unavailable assets without touching other tenants", async () => {
    const db = makeDbWithTenant();
    const store = makeVppStore(db);

    db.store.vpp_asset.push(
      {
        organizationId,
        adamId: "111",
        name: "Pages",
        totalLicenses: 4,
        availableLicenses: 4,
      },
      {
        organizationId: otherOrganizationId,
        adamId: "111",
        name: "Pages",
        totalLicenses: 4,
        availableLicenses: 4,
      },
    );

    await runEffect(store.markAssetsUnavailable(organizationId, ["111"]));

    expect(db.store.vpp_asset[0]).toMatchObject({ totalLicenses: 0, availableLicenses: 0 });
    expect(db.store.vpp_asset[1]).toMatchObject({ totalLicenses: 4, availableLicenses: 4 });
  });

  it("does not rewrite an asset an earlier sync already zeroed", async () => {
    const db = makeDbWithTenant();
    const store = makeVppStore(db);
    const updatedAt = new Date("2026-01-01T00:00:00.000Z");

    await runEffect(store.insertTenant(organizationId, { encryptedToken: "sealed" }));

    db.store.vpp_asset.push({
      organizationId,
      adamId: "111",
      name: "Pages",
      totalLicenses: 0,
      availableLicenses: 0,
      assignedLicenses: 0,
      retiredLicenses: 0,
      lastSyncedAt: null,
      createdAt: updatedAt,
      updatedAt,
    });

    await runEffect(store.markAssetsUnavailable(organizationId, ["111"]));

    // Repeated syncs of a removed asset are no-ops, matching how ABM leaves an
    // already-removed device untouched.
    expect(db.store.vpp_asset[0]!.updatedAt).toEqual(updatedAt);
  });
});
