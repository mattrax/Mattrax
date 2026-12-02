import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { HttpClientTest } from "./httpClient.js";
import { schema } from "@mattrax/enterprise-core";
import { MdmOrigin } from "@mattrax/management-backend";
import type { DdmDeclarationItems } from "@mattrax/management-backend";
import { ManagementBackendEnterpriseLive } from "@mattrax/mdm-apple";
import { configurationDeclarationIdentifier } from "@mattrax/mdm-core";
import { appleIdentityCertificate, makeDb, tableName } from "./fake-db.js";

const origin = "https://policies.test";

const authSecret = "os-update-enforcement-secret";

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

const device = (overrides: { osEdition?: string; osVersion?: string } = {}) => ({
  id: "device-1",
  organizationId: "org-1",
  proto: "apple",
  status: "enrolled",
  name: "device-1",
  dmIdentifier: "udid-1",
  dmIdentityFingerprint: "fingerprint-1",
  osEdition: overrides.osEdition ?? "iOS",
  osVersion: overrides.osVersion ?? "18.1",
  enrolledAt: new Date("2026-01-01T00:00:00Z"),
  lastSeenAt: new Date("2026-01-01T00:00:00Z"),
});

const appleRow = (
  overrides: { declarationMode?: "ddm" | "legacy"; enrollmentMode?: "device" | "user" } = {},
) => ({
  deviceId: "device-1",
  declarationMode: overrides.declarationMode ?? "ddm",
  enrollmentMode: overrides.enrollmentMode ?? "device",
});

const rule = (
  overrides: {
    kind?: string;
    minimumVersion?: string | null;
    enforcement?: "off" | "warn" | "enforce";
    deferralDays?: number;
    updatedAt?: Date;
  } = {},
) => ({
  kind: overrides.kind ?? "mttx.apple.osUpdate.ios",
  data: {
    minimumVersion: overrides.minimumVersion === undefined ? "18.2" : overrides.minimumVersion,
    enforcement: overrides.enforcement ?? "enforce",
    deferralDays: overrides.deferralDays ?? 7,
    savedAtMs: (overrides.updatedAt ?? new Date("2026-11-15T12:00:00.000Z")).getTime(),
  },
  updatedAt: overrides.updatedAt ?? new Date("2026-11-15T12:00:00.000Z"),
});

const policyRow = (updatedAt: Date) => ({
  id: "policy-1",
  organizationId: "org-1",
  name: "OS updates",
  notes: null,
  priority: 0,
  systemKey: "os-updates",
  enabled: true,
  createdAt: new Date("2026-01-01T00:00:00Z"),
  updatedAt,
});

const assignment = () => ({
  organizationId: "org-1",
  deviceId: "device-1",
  policyId: "policy-1",
  mode: "include",
  createdAt: new Date("2026-01-01T00:00:00Z"),
});

const appleScope = {
  _tag: "device" as const,
  udid: "udid-1",
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-1",
  identityCertificateSerial: "A1:B2:C3",
  mdmOrigin,
};

const makeBackend = (
  options: {
    device?: ReturnType<typeof device>;
    apple?: ReturnType<typeof appleRow>;
    rule?: ReturnType<typeof rule> | null;
  } = {},
) => {
  const ruleValue = options.rule === undefined ? rule() : options.rule;

  const db = makeDb({
    [tableName(schema.organization)]: [organization("org-1")],
    [tableName(schema.device)]: [options.device ?? device()],
    [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate()],
    [tableName(schema.deviceApple)]: [options.apple ?? appleRow()],
    ...(ruleValue === null
      ? {}
      : {
          [tableName(schema.policy)]: [policyRow(ruleValue.updatedAt)],
          [tableName(schema.configuration)]: [
            {
              kind: ruleValue.kind,
              policyId: "policy-1",
              scope: "device",
              data: ruleValue.data,
              hash: `os-update-hash-${ruleValue.data.savedAtMs}`,
            },
          ],
          [tableName(schema.devicePolicy)]: [assignment()],
        }),
  });

  // SAFETY: The fake store implements only the query chains these tests exercise.
  const backend = ManagementBackendEnterpriseLive.make({
    db: db as any,
    origin,
    authSecret,
  });

  return { backend, db };
};

const declarationFor = (items: DdmDeclarationItems, kind: string) =>
  items.configurations.find(
    (item) => item.identifier === configurationDeclarationIdentifier("policy-1", kind),
  );

describe("Apple DDM software-update enforcement delivery", () => {
  it("delivers an enforcing OS-update policy as a declaration", async () => {
    const { backend } = makeBackend();

    const items = await run(backend.getAppleDeclarationItems(appleScope));
    const entry = declarationFor(items, "mttx.apple.osUpdate.ios");

    expect(entry).toBeTruthy();
    // The served token is the stored content hash, which is what declaration
    // reports carry back; policy delivery evidence can compare them directly.
    expect(entry!.serverToken).toBe(`os-update-hash-${rule().data.savedAtMs}`);
    expect(
      items.activations.find((item) => item.identifier === "direct:policy-1"),
    ).toBeTruthy();

    const declaration = await run(
      backend.getAppleDeclaration(
        appleScope,
        "configuration",
        configurationDeclarationIdentifier("policy-1", "mttx.apple.osUpdate.ios"),
      ),
    );

    expect(declaration).toEqual({
      Type: "com.apple.configuration.softwareupdate.enforcement.specific",
      Identifier: configurationDeclarationIdentifier("policy-1", "mttx.apple.osUpdate.ios"),
      ServerToken: entry!.serverToken,
      Payload: {
        TargetOSVersion: "18.2",
        TargetLocalDateTime: "2026-11-22T12:00:00",
      },
    });
  });

  it("rotates the server token when the policy is saved again", async () => {
    const first = makeBackend();
    const second = makeBackend({
      rule: rule({ updatedAt: new Date("2026-11-16T12:00:00.000Z") }),
    });

    const firstItems = await run(first.backend.getAppleDeclarationItems(appleScope));
    const secondItems = await run(second.backend.getAppleDeclarationItems(appleScope));

    expect(declarationFor(firstItems, "mttx.apple.osUpdate.ios")?.serverToken).not.toBe(
      declarationFor(secondItems, "mttx.apple.osUpdate.ios")?.serverToken,
    );
  });

  it("delivers nothing for warn, off, or a missing minimum", async () => {
    for (const value of [
      rule({ enforcement: "warn" }),
      rule({ enforcement: "off", minimumVersion: null }),
      rule({ minimumVersion: null }),
    ]) {
      const { backend } = makeBackend({ rule: value });
      const items = await run(backend.getAppleDeclarationItems(appleScope));

      expect(declarationFor(items, value.kind)).toBeUndefined();
    }
  });

  it("delivers nothing when the OS or delivery mode cannot apply DDM", async () => {
    const cases = [
      { device: device({ osVersion: "16.7" }) },
      { device: device({ osEdition: "macOS", osVersion: "13.6" }) },
      { apple: appleRow({ declarationMode: "legacy" }) },
      { apple: appleRow({ enrollmentMode: "user" }) },
      { rule: null },
    ];

    for (const input of cases) {
      const { backend } = makeBackend(input);
      const items = await run(backend.getAppleDeclarationItems(appleScope));

      expect(declarationFor(items, "mttx.apple.osUpdate.ios")).toBeUndefined();
      expect(
        await run(
          backend.getAppleDeclaration(
            appleScope,
            "configuration",
            configurationDeclarationIdentifier("policy-1", "mttx.apple.osUpdate.ios"),
          ),
        ),
      ).toBeNull();
    }
  });

  it("keeps iOS and iPadOS rules separate", async () => {
    const { backend } = makeBackend({
      device: device({ osEdition: "iPadOS", osVersion: "18.1" }),
      rule: rule({ kind: "mttx.apple.osUpdate.ios", minimumVersion: "18.2" }),
    });

    const items = await run(backend.getAppleDeclarationItems(appleScope));

    expect(declarationFor(items, "mttx.apple.osUpdate.ios")).toBeUndefined();
    expect(declarationFor(items, "mttx.apple.osUpdate.ipados")).toBeUndefined();
  });
});
