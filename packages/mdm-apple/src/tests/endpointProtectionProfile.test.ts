import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import type { Schema } from "effect";
import { schema } from "@mattrax/enterprise-core";
import { MdmOrigin } from "@mattrax/management-backend";
import {
  ManagementBackendEnterpriseLive,
  openCommandPayload,
  sealLegacyInstallProfilePayload,
} from "@mattrax/mdm-apple";
import {
  ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
  buildEndpointProtectionProfile,
} from "@mattrax/dm-apple";
import { HttpClientTest } from "./httpClient.js";
import {
  appleIdentityCertificate,
  dbRows,
  jsonValue,
  makeDb,
  tableName,
} from "./fake-db.js";

const origin = "https://enterprise.test";
const authSecret = "enterprise-test-secret";
const mdmOrigin = new MdmOrigin({ url: origin });
const now = new Date("2026-12-02T10:00:00.000Z");

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const organization = {
  id: "org-1",
  name: "First",
  slug: "first",
  logo: null,
  metadata: null,
  stripeCustomerId: null,
  createdAt: now,
  updatedAt: now,
};

const device = (osEdition: string) => ({
  id: "device-1",
  organizationId: "org-1",
  proto: "apple" as const,
  status: "enrolled" as const,
  name: "device-1",
  serial: "SERIAL-device-1",
  model: "MacBookPro18,3",
  osEdition,
  dmIdentifier: "udid-device-1",
  dmIdentityFingerprint: "fingerprint-1",
  enrolledAt: now,
  lastSeenAt: now,
});

const scope = {
  _tag: "device" as const,
  udid: "udid-device-1",
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-1",
  identityCertificateSerial: "0a1b2c",
  clientIp: "203.0.113.9",
  userAgent: "MDM/1.0",
  mdmOrigin,
};

const securitySettings = (requireEndpointProtection: boolean) => ({
  organizationId: "org-1",
  requireEndpointProtection,
  retentionDays: 90,
  notificationEmails: [],
  createdByAccountId: null,
  updatedByAccountId: null,
  createdAt: now,
  updatedAt: now,
});

const command = (id: string, payload: Schema.Json, createdAt: Date, requestType = "InstallProfile") => ({
  id,
  organizationId: "org-1",
  deviceId: "device-1",
  userId: null,
  requestType,
  payload,
  status: "succeeded" as const,
  dedupeKey: null,
  expiresAt: null,
  createdAt,
  updatedAt: createdAt,
});

const setup = async (options: {
  readonly osEdition: string;
  readonly required: boolean;
  readonly history: Array<ReturnType<typeof command>>;
}) => {
  const db = makeDb({
    [tableName(schema.organization)]: [organization],
    [tableName(schema.device)]: [device(options.osEdition)],
    [tableName(schema.scepIssuedCertificate)]: [
      appleIdentityCertificate({ serial: "a1b2c", deviceId: "device-1" }),
    ],
    [tableName(schema.securitySettings)]: [securitySettings(options.required)],
    [tableName(schema.deviceCommand)]: options.history,
  });

  // SAFETY: the fake store implements only the query chains this test uses.
  const backend = ManagementBackendEnterpriseLive.make({ db: db as any, origin, authSecret });

  return { db, backend };
};

const openedProfileCommands = async (db: ReturnType<typeof makeDb>) =>
  Promise.all(
    dbRows(db, tableName(schema.deviceCommand))
      .filter((row) => row.requestType === "InstallProfile")
      .map(async (row) => ({
        row,
        payload: await openCommandPayload(authSecret, jsonValue(row.payload)),
      })),
  );

describe("endpoint-protection profile delivery", () => {
  it("removes a profile older than the 200-command history window", async () => {
    const endpointProfile = await buildEndpointProtectionProfile({
      serverUrl: `${origin}/api`,
      deviceToken: "token",
      intervalSeconds: 900,
    });
    const endpointPayload = await sealLegacyInstallProfilePayload(authSecret, {
      identifier: ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
      policyId: ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
      kind: "com.mattrax.endpoint-protection",
      content: endpointProfile,
    });
    // A non-Mattrax profile keeps the script sync from removing its own
    // profiles while the endpoint history window is exercised.
    const otherProfile = new TextEncoder().encode(
      '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>PayloadIdentifier</key><string>com.example.other.profile</string></dict></plist>',
    );
    const otherPayload = await sealLegacyInstallProfilePayload(authSecret, {
      identifier: "com.example.other.profile",
      policyId: "other",
      kind: "com.example.other",
      content: otherProfile,
    });

    const history = [
      command(
        "command-endpoint",
        endpointPayload,
        new Date(now.getTime() - 10 * 24 * 60 * 60 * 1000),
      ),
      ...Array.from({ length: 205 }, (_, index) =>
        command(
          `command-${index}`,
          otherPayload,
          new Date(now.getTime() - (204 - index) * 60 * 1000),
        ),
      ),
    ];
    const { db, backend } = await setup({
      osEdition: "macOS",
      required: false,
      history,
    });

    await run(backend.appleManagementCheckin(scope));

    const removals = await Promise.all(
      dbRows(db, tableName(schema.deviceCommand))
        .filter((row) => row.requestType === "RemoveProfile")
        .map((row) => openCommandPayload(authSecret, jsonValue(row.payload))),
    );

    expect(removals).toContainEqual({
      Identifier: ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
    });
  });

  it("does not deliver the collector profile to a non-macOS Apple device", async () => {
    const { db, backend } = await setup({
      osEdition: "iPadOS",
      required: true,
      history: [],
    });

    await run(backend.appleManagementCheckin(scope));

    const profiles = await openedProfileCommands(db);
    const endpoint = profiles.find(({ payload }) =>
      JSON.stringify(payload).includes("com.mattrax.endpoint-protection"),
    );

    expect(endpoint).toBeUndefined();
  });
});
