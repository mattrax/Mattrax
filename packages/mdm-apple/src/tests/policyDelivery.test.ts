import { describe, expect, it } from "vitest";
import { HttpClientTest } from "./httpClient.js";
import type { Schema } from "effect";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import { MdmOrigin } from "@mattrax/management-backend";
import { ManagementBackendEnterpriseLive } from "@mattrax/mdm-apple";
import { configurationDeclarationIdentifier } from "@mattrax/mdm-core";
import { createWindowsBackend } from "@mattrax/mdm-windows";
import { appleIdentityCertificate, makeDb, tableName } from "./fake-db.js";

const origin = "https://policies.test";

const authSecret = "policy-delivery-secret";

const mdmOrigin = new MdmOrigin({ url: origin });

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const organization = (id: string) => ({
  id,
  name: id,
  slug: id,
  logo: null,
  metadata: null,
  stripeCustomerId: null,
  createdAt: new Date("2026-01-01T00:00:00Z"),
  updatedAt: new Date("2026-01-01T00:00:00Z"),
});

const device = (id: string, dmIdentifier: string, organizationId: string) => ({
  id,
  organizationId,
  proto: "apple",
  status: "enrolled",
  name: id,
  dmIdentifier,
  dmIdentityFingerprint: "fingerprint-1",
  enrolledAt: new Date("2026-01-01T00:00:00Z"),
  lastSeenAt: new Date("2026-01-01T00:00:00Z"),
});

const policy = (id: string, organizationId: string, priority: number) => ({
  id,
  organizationId,
  name: id,
  notes: null,
  priority,
  createdAt: new Date("2026-01-01T00:00:00Z"),
  updatedAt: new Date(Date.UTC(2026, 0, 1, 0, priority)),
});

const configuration = (
  policyId: string,
  kind: string,
  data: Schema.Json,
  hash: string,
  scope: "device" | "user" = "device",
) => ({
  policyId,
  kind,
  data,
  hash,
  scope,
});

const appleScope = {
  _tag: "device" as const,
  udid: "udid-1",
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-1",
  identityCertificateSerial: "A1:B2:C3",
  mdmOrigin,
};

describe("Apple declaration delivery uses resolved policy", () => {
  it("delivers only the winning policy for a duplicated kind", async () => {
    const kind = "mttx.apple.declaration.wifi";

    const db = makeDb({
      [tableName(schema.organization)]: [organization("org-1")],
      [tableName(schema.device)]: [device("device-1", "udid-1", "org-1")],
      [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate()],
      [tableName(schema.enterpriseGroup)]: [
        { id: "group-1", organizationId: "org-1", name: "Engineering" },
      ],
      [tableName(schema.groupDevice)]: [{ groupId: "group-1", deviceId: "device-1" }],
      [tableName(schema.groupPolicy)]: [
        { groupId: "group-1", policyId: "low", mode: "include" },
        { groupId: "group-1", policyId: "high", mode: "include" },
      ],
      [tableName(schema.policy)]: [policy("low", "org-1", 1), policy("high", "org-1", 10)],
      [tableName(schema.configuration)]: [
        configuration("low", kind, { kind: "com.apple.configuration.wifi" }, "hash-low"),
        configuration("high", kind, { kind: "com.apple.configuration.wifi" }, "hash-high"),
      ],
    });

    // SAFETY: The fake store implements only the query chains these tests exercise.
    const backend = ManagementBackendEnterpriseLive.make({ db: db as any, origin, authSecret });

    const items = await run(backend.getAppleDeclarationItems(appleScope));

    const policyConfigurations = items.configurations.filter(
      (item) => item.identifier.startsWith("high:") || item.identifier.startsWith("low:"),
    );

    expect(policyConfigurations).toHaveLength(1);
    expect(policyConfigurations[0].identifier).toBe(`high:${kind}`);
  });

  it("bounds declaration-token fan-out concurrency", async () => {
    const policyIds = ["p1", "p2", "p3", "p4", "p5", "p6"];

    const db = makeDb({
      [tableName(schema.organization)]: [organization("org-1")],
      [tableName(schema.device)]: [device("device-1", "udid-1", "org-1")],
      [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate()],
      [tableName(schema.enterpriseGroup)]: [
        { id: "group-1", organizationId: "org-1", name: "Engineering" },
      ],
      [tableName(schema.groupDevice)]: [{ groupId: "group-1", deviceId: "device-1" }],
      [tableName(schema.groupPolicy)]: policyIds.map((policyId) => ({
        groupId: "group-1",
        policyId,
        mode: "include" as const,
      })),
      [tableName(schema.policy)]: policyIds.map((policyId, index) =>
        policy(policyId, "org-1", index + 1),
      ),
      [tableName(schema.configuration)]: policyIds.map((policyId, index) =>
        configuration(
          policyId,
          `mttx.apple.custom.setting${index}`,
          { kind: "com.apple.configuration.wifi" },
          `hash-${policyId}`,
        ),
      ),
    });

    // SAFETY: The fake store implements only the query chains these tests exercise.
    const backend = ManagementBackendEnterpriseLive.make({ db: db as any, origin, authSecret });

    const originalDigest = crypto.subtle.digest;
    let active = 0;
    let peak = 0;

    crypto.subtle.digest = (async (...args: Parameters<typeof originalDigest>) => {
      active += 1;
      peak = Math.max(peak, active);

      try {
        await new Promise<void>((resolve) => {
          setTimeout(() => resolve(), 2);
        });

        return await originalDigest.apply(crypto.subtle, args);
      } finally {
        active -= 1;
      }
    }) as typeof crypto.subtle.digest;

    try {
      const items = await run(backend.getAppleDeclarationItems(appleScope));

      expect(items.configurations.length).toBeGreaterThan(policyIds.length);
      expect(peak).toBeLessThanOrEqual(4);
    } finally {
      crypto.subtle.digest = originalDigest;
    }
  });

  it("removes a group include when the device directly excludes the policy", async () => {
    const kind = "mttx.apple.declaration.wifi";

    const db = makeDb({
      [tableName(schema.organization)]: [organization("org-1")],
      [tableName(schema.device)]: [device("device-1", "udid-1", "org-1")],
      [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate()],
      [tableName(schema.enterpriseGroup)]: [
        { id: "group-1", organizationId: "org-1", name: "Engineering" },
      ],
      [tableName(schema.groupDevice)]: [{ groupId: "group-1", deviceId: "device-1" }],
      [tableName(schema.groupPolicy)]: [
        { groupId: "group-1", policyId: "policy-a", mode: "include" },
      ],
      [tableName(schema.devicePolicy)]: [
        { deviceId: "device-1", policyId: "policy-a", mode: "exclude" },
      ],
      [tableName(schema.policy)]: [policy("policy-a", "org-1", 5)],
      [tableName(schema.configuration)]: [
        configuration("policy-a", kind, { kind: "com.apple.configuration.wifi" }, "hash-a"),
      ],
    });

    // SAFETY: The fake store implements only the query chains these tests exercise.
    const backend = ManagementBackendEnterpriseLive.make({ db: db as any, origin, authSecret });

    const items = await run(backend.getAppleDeclarationItems(appleScope));
    expect(items.configurations.some((item) => item.identifier.startsWith("policy-a:"))).toBe(
      false,
    );
  });
});

describe("Apple app protection delivery", () => {
  const kind = "mttx.appProtection";

  const make = (
    osEdition: string,
    enrollmentMode: "user" | "device",
    data: Schema.Json = { blockSaveAs: true },
  ) =>
    makeDb({
      [tableName(schema.organization)]: [organization("org-1")],
      [tableName(schema.device)]: [
        { ...device("device-1", "udid-1", "org-1"), osEdition },
      ],
      [tableName(schema.deviceApple)]: [
        {
          deviceId: "device-1",
          organizationId: "org-1",
          enrollmentMode,
          declarationMode: "ddm",
        },
      ],
      [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate()],
      [tableName(schema.policy)]: [policy("policy-1", "org-1", 0)],
      [tableName(schema.devicePolicy)]: [
        { deviceId: "device-1", policyId: "policy-1", mode: "include" },
      ],
      [tableName(schema.configuration)]: [
        configuration("policy-1", kind, data, "app-protection-hash"),
      ],
    });

  const identifiers = async (osEdition: string, enrollmentMode: "user" | "device") => {
    const backend = ManagementBackendEnterpriseLive.make({
      db: make(osEdition, enrollmentMode) as any,
      origin,
      authSecret,
    });
    const items = await run(backend.getAppleDeclarationItems(appleScope));

    return items.configurations.map((item) => item.identifier);
  };

  it("delivers the Apple projection to an iOS User Enrollment device", async () => {
    expect(await identifiers("iOS", "user")).toContain(
      configurationDeclarationIdentifier("policy-1", kind),
    );
    expect(await identifiers("iPadOS", "user")).toContain(
      configurationDeclarationIdentifier("policy-1", kind),
    );
  });

  it("reports the policy as unsupported everywhere Apple has no BYOD subset", async () => {
    const identifier = configurationDeclarationIdentifier("policy-1", kind);

    for (const osEdition of ["macOS 15", "watchOS 11", "tvOS 18", "visionOS 2"]) {
      expect(await identifiers(osEdition, "user")).not.toContain(identifier);
    }

    // A supervised iOS device is not BYOD and gets no inert profile either.
    expect(await identifiers("iOS", "device")).not.toContain(identifier);
  });

  it("serves the profile behind the legacy declaration to a BYOD device", async () => {
    const backend = ManagementBackendEnterpriseLive.make({
      db: make("iOS", "user", { blockCopyPaste: true, blockSaveAs: true }) as any,
      origin,
      authSecret,
    });
    const identifier = configurationDeclarationIdentifier("policy-1", kind);
    const declaration = await run(
      backend.getAppleDeclaration(appleScope, "configuration", identifier),
    );

    expect(declaration?.Payload).toMatchObject({
      ProfileURL: expect.stringContaining(
        `/mdm/apple/profiles/device-1/policy-1/${kind}?token=`,
      ),
    });

    const profile = await run(
      backend.getAppleProfile!("policy-1" as never, kind, "device-1" as never),
    );
    expect(profile).not.toBeNull();

    const text = new TextDecoder().decode(profile!.content);
    expect(text).toContain("com.apple.applicationaccess");
    expect(text).toContain("allowOpenFromManagedToUnmanaged");
    expect(text).toContain("requireManagedPasteboard");
  });

  it("does not serve the app-protection profile to a non-BYOD device", async () => {
    for (const [osEdition, enrollmentMode] of [
      ["iOS", "device"],
      ["macOS 15", "user"],
    ] as const) {
      const backend = ManagementBackendEnterpriseLive.make({
        db: make(osEdition, enrollmentMode) as any,
        origin,
        authSecret,
      });

      expect(
        await run(backend.getAppleProfile!("policy-1" as never, kind, "device-1" as never)),
      ).toBeNull();
    }
  });

  it("does not advertise an Android-only configuration on Apple", async () => {
    const identifier = configurationDeclarationIdentifier("policy-1", kind);
    const backend = ManagementBackendEnterpriseLive.make({
      db: make("iOS", "user", { requireWorkProfileLock: true }) as any,
      origin,
      authSecret,
    });
    const items = await run(backend.getAppleDeclarationItems(appleScope));

    expect(items.configurations.map((item) => item.identifier)).not.toContain(identifier);
    expect(
      await run(backend.getAppleDeclaration(appleScope, "configuration", identifier)),
    ).toBeNull();
    expect(
      await run(backend.getAppleProfile!("policy-1" as never, kind, "device-1" as never)),
    ).toBeNull();
  });
});

describe("Windows command delivery uses resolved policy", () => {
  it("sends only the winning policy for a duplicated kind", async () => {
    const kind = "mttx.windows.custom.wifi";

    const db = makeDb({
      [tableName(schema.organization)]: [organization("org-1")],
      [tableName(schema.device)]: [{ ...device("device-1", "win-1", "org-1"), proto: "win" }],
      [tableName(schema.enterpriseGroup)]: [
        { id: "group-1", organizationId: "org-1", name: "Engineering" },
      ],
      [tableName(schema.groupDevice)]: [{ groupId: "group-1", deviceId: "device-1" }],
      [tableName(schema.groupPolicy)]: [
        { groupId: "group-1", policyId: "low", mode: "include" },
        { groupId: "group-1", policyId: "high", mode: "include" },
      ],
      [tableName(schema.policy)]: [policy("low", "org-1", 1), policy("high", "org-1", 10)],
      [tableName(schema.configuration)]: [
        configuration(
          "low",
          kind,
          { omaUri: "./Vendor/MSFT/WiFi/Profile/Test", value: "low" },
          "hash-low",
        ),
        configuration(
          "high",
          kind,
          { omaUri: "./Vendor/MSFT/WiFi/Profile/Test", value: "high" },
          "hash-high",
        ),
      ],
    });

    // SAFETY: The fake store implements only the query chains these tests exercise.
    const backend = createWindowsBackend({
      db: db as any,
      origin,
      authSecret,
      windowsOrganizationId: "org-1",
    });

    const response = await run(
      backend.windowsManagementCheckin(
        { deviceId: "win-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "win-1",
          target: origin,
          statuses: [],
          alerts: [],
        },
      ),
    );

    const policyCommands = response.commands.filter((command) =>
      command.locURI?.includes("/WiFi/Profile/Test"),
    );

    expect(policyCommands).toHaveLength(1);
    expect(policyCommands[0]).toMatchObject({ kind: "Replace", data: "high" });
  });

  it("delivers user-scoped OMA-URIs on the device channel", async () => {
    // Windows has no per-login policy channel: a `./User/` CSP applies to
    // every user of the device, so the device check-in must carry it.
    const kind = "mttx.windows.custom.education";

    const db = makeDb({
      [tableName(schema.organization)]: [organization("org-1")],
      [tableName(schema.device)]: [{ ...device("device-1", "win-1", "org-1"), proto: "win" }],
      [tableName(schema.policy)]: [policy("policy-a", "org-1", 0)],
      [tableName(schema.devicePolicy)]: [
        { deviceId: "device-1", policyId: "policy-a", mode: "include" },
      ],
      [tableName(schema.configuration)]: [
        configuration(
          "policy-a",
          kind,
          {
            omaUri: "./User/Vendor/MSFT/Policy/Config/Education/AllowGraphingCalculator",
            value: 1,
          },
          "hash-user",
          "user",
        ),
      ],
    });

    // SAFETY: The fake store implements only the query chains these tests exercise.
    const backend = createWindowsBackend({
      db: db as any,
      origin,
      authSecret,
      windowsOrganizationId: "org-1",
    });

    const response = await run(
      backend.windowsManagementCheckin(
        { deviceId: "win-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "win-1",
          target: origin,
          statuses: [],
          alerts: [],
        },
      ),
    );

    const userCommand = response.commands.find((command) =>
      command.locURI?.includes("/Education/AllowGraphingCalculator"),
    );

    expect(userCommand).toMatchObject({ kind: "Replace", data: "1" });
  });
});
