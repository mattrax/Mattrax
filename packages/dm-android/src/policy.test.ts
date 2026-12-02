import { readFileSync } from "node:fs";
import { Result } from "effect";
import type { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { compileAndroidPolicy } from "./policy.js";

const compile = (configurations: Parameters<typeof compileAndroidPolicy>[0]) => {
  const result = compileAndroidPolicy(configurations);

  expect(Result.isSuccess(result)).toBe(true);

  if (Result.isFailure(result)) throw result.failure;

  return result.success;
};

const pem = `-----BEGIN CERTIFICATE-----
MIIBkTCB+wIJAOq0m8gE9j4zMA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnJv
b3RDQTAeFw0yNjAxMDEwMDAwMDBaFw0zNjAxMDEwMDAwMDBaMBExDzANBgNVBAMM
BnJvb3RDQTCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAMJv6hV0dWZ0
-----END CERTIFICATE-----
`;

describe("Android certificate policy", () => {
  it("compiles a trusted root into an ONC user CA", () => {
    const policy = compile([
      {
        kind: "mttx.android.certificate.corp",
        data: { pem },
      },
    ]);

    expect(policy.openNetworkConfiguration).toMatchObject({
      Type: "UnencryptedConfiguration",
      NetworkConfigurations: [],
      Certificates: [
        {
          GUID: "mattrax-policy-corp",
          Type: "Authority",
          TrustBits: ["Web"],
        },
      ],
    });

    const certificate = (
      policy.openNetworkConfiguration as { Certificates: Array<{ X509: string }> }
    ).Certificates[0];

    expect(certificate?.X509).toBe(
      "MIIBkTCB+wIJAOq0m8gE9j4zMA0GCSqGSIb3DQEBCwUAMBExDzANBgNVBAMMBnJvb3RDQTAeFw0yNjAxMDEwMDAwMDBaFw0zNjAxMDEwMDAwMDBaMBExDzANBgNVBAMMBnJvb3RDQTCCASIwDQYJKoZIhvcNAQEBBQADggEPADCCAQoCggEBAMJv6hV0dWZ0",
    );
  });

  it("keeps ONC certificate GUIDs unique across policies", () => {
    const policy = compile([
      { kind: "mttx.android.certificate.corp", data: { pem }, policyId: "policy-a" },
      { kind: "mttx.android.certificate.corp", data: { pem }, policyId: "policy-b" },
    ]);
    const certificates = (
      policy.openNetworkConfiguration as { Certificates: Array<{ GUID: string }> }
    ).Certificates;

    expect(certificates.map((entry) => entry.GUID)).toEqual([
      "mattrax-policya-corp",
      "mattrax-policyb-corp",
    ]);
  });

  it("keeps an existing network configuration alongside the CA", () => {
    const policy = compile([
      {
        kind: "mttx.android.policy.wifi",
        data: {
          policy: {
            openNetworkConfiguration: {
              Type: "UnencryptedConfiguration",
              NetworkConfigurations: [{ GUID: "wifi", Name: "Corp" }],
            },
          },
        },
      },
      { kind: "mttx.android.certificate.corp", data: { pem } },
    ]);

    expect(policy.openNetworkConfiguration).toMatchObject({
      NetworkConfigurations: [{ GUID: "wifi", Name: "Corp" }],
      Certificates: [{ GUID: "mattrax-policy-corp" }],
    });
  });
});

describe("Android app protection policy", () => {
  const appProtection = (data: Record<string, boolean>) => ({ kind: "mttx.appProtection", data });
  const allProtections = appProtection({
    blockCopyPaste: true,
    blockSaveAs: true,
    requireWorkProfileLock: true,
    encryptWorkData: true,
  });

  it("compiles the work profile protections into one policy", () => {
    const policy = compile([allProtections]);

    // COPY_FROM_WORK_TO_PERSONAL_DISALLOWED is AMAPI's default, so
    // blockCopyPaste adds no switch.
    expect(policy.crossProfilePolicies).toEqual({
      crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
    });
    expect(policy.passwordPolicies).toEqual([
      {
        passwordScope: "SCOPE_PROFILE",
        unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
        passwordQuality: "SOMETHING",
      },
    ]);
    expect(policy.passwordRequirements).toBeUndefined();
    expect(policy.encryptionPolicy).toBe("ENABLED_WITH_PASSWORD");
  });

  it("adds nothing when the only Android setting is AMAPI's default", () => {
    expect(compile([appProtection({ blockCopyPaste: true })])).toEqual({});
  });

  it("raises a weaker device policy and never lowers a stricter one", () => {
    const weakerDevice = {
      kind: "mttx.android.policy.byod",
      data: {
        policy: {
          crossProfilePolicies: { crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_ALLOWED" },
          passwordPolicies: [{ passwordScope: "SCOPE_DEVICE", passwordQuality: "NUMERIC" }],
          encryptionPolicy: "ENABLED_WITHOUT_PASSWORD",
        },
      },
    } as const;

    expect(compile([weakerDevice, allProtections])).toMatchObject({
      crossProfilePolicies: { crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED" },
      passwordPolicies: [
        { passwordScope: "SCOPE_DEVICE", passwordQuality: "NUMERIC" },
        { passwordScope: "SCOPE_PROFILE", unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK" },
      ],
      encryptionPolicy: "ENABLED_WITH_PASSWORD",
    });
  });

  it("keeps a device-scoped passcode valid and puts the work lock in passwordPolicies", () => {
    const device = {
      kind: "mttx.android.policy.byod",
      data: {
        policy: {
          passwordPolicies: [
            { passwordScope: "SCOPE_DEVICE", passwordQuality: "COMPLEX", passwordMinimumLength: 12 },
          ],
        },
      },
    } as const;

    const policy = compile([device, allProtections]);
    const entries = policy.passwordPolicies as Array<Schema.JsonObject>;

    expect(entries[0]).toEqual({
      passwordScope: "SCOPE_DEVICE",
      passwordQuality: "COMPLEX",
      passwordMinimumLength: 12,
    });
    expect(entries[0]).not.toHaveProperty("unifiedLockSettings");
    expect(entries[1]).toMatchObject({
      passwordScope: "SCOPE_PROFILE",
      unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
    });
    expect(policy.passwordRequirements).toBeUndefined();
  });

  it("leaves a legacy device passwordRequirements object untouched", () => {
    const requirements = {
      passwordScope: "SCOPE_DEVICE",
      passwordQuality: "COMPLEX",
      passwordMinimumLength: 12,
    };
    const device = {
      kind: "mttx.android.policy.byod",
      data: { policy: { passwordRequirements: requirements } },
    } as const;

    const policy = compile([device, allProtections]);

    expect(policy.passwordRequirements).toEqual(requirements);
    expect(policy.passwordPolicies).toEqual([
      {
        passwordScope: "SCOPE_PROFILE",
        unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
        passwordQuality: "SOMETHING",
      },
    ]);
  });

  it("produces the same policy regardless of application order", () => {
    const device = {
      kind: "mttx.android.policy.byod",
      data: {
        policy: {
          crossProfilePolicies: {
            crossProfileCopyPaste: "CROSS_PROFILE_COPY_PASTE_ALLOWED",
            crossProfileDataSharing: "DATA_SHARING_FROM_WORK_TO_PERSONAL_DISALLOWED",
          },
          passwordPolicies: [{ passwordScope: "SCOPE_DEVICE", passwordQuality: "COMPLEX" }],
          encryptionPolicy: "ENABLED_WITH_PASSWORD",
        },
      },
    } as const;

    const forward = compile([device, allProtections]);
    const reverse = compile([allProtections, device]);

    expect(reverse).toEqual(forward);
    expect(forward).toMatchObject({
      crossProfilePolicies: {
        // app protection does not touch copy/paste; AMAPI's default already
        // blocks work-to-personal and the device policy explicitly allowed it.
        crossProfileCopyPaste: "CROSS_PROFILE_COPY_PASTE_ALLOWED",
        crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
      },
      passwordPolicies: [
        { passwordScope: "SCOPE_DEVICE", passwordQuality: "COMPLEX" },
        { passwordScope: "SCOPE_PROFILE", unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK" },
      ],
      encryptionPolicy: "ENABLED_WITH_PASSWORD",
    });
  });

  it("resolves three fragments identically in every order", () => {
    const share = {
      kind: "mttx.android.policy.share",
      data: { policy: { crossProfilePolicies: { crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_ALLOWED" } } },
    } as const;
    const passcode = {
      kind: "mttx.android.policy.passcode",
      data: { policy: { passwordPolicies: [{ passwordScope: "SCOPE_DEVICE", passwordQuality: "NUMERIC" }] } },
    } as const;

    const orders = [
      [share, passcode, allProtections],
      [allProtections, passcode, share],
      [passcode, allProtections, share],
      [allProtections, share, passcode],
    ] as const;

    const compiled = orders.map((order) => compile([...order]));

    for (const policy of compiled) expect(policy).toEqual(compiled[0]);
  });

  it("removes the protection policy when the configuration is deleted", () => {
    const device = {
      kind: "mttx.android.policy.byod",
      data: {
        policy: {
          crossProfilePolicies: { crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_ALLOWED" },
          passwordPolicies: [{ passwordScope: "SCOPE_DEVICE", passwordQuality: "COMPLEX" }],
          encryptionPolicy: "ENABLED_WITHOUT_PASSWORD",
        },
      },
    } as const;

    const withProtection = compile([device, allProtections]);
    const afterDeletion = compile([device]);

    expect(withProtection).not.toEqual(afterDeletion);
    expect(afterDeletion).toMatchObject({
      crossProfilePolicies: { crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_ALLOWED" },
      passwordPolicies: [{ passwordScope: "SCOPE_DEVICE", passwordQuality: "COMPLEX" }],
      encryptionPolicy: "ENABLED_WITHOUT_PASSWORD",
    });
    expect(afterDeletion.passwordPolicies).not.toContainEqual(
      expect.objectContaining({ passwordScope: "SCOPE_PROFILE" }),
    );
  });

  it("only emits enum values the AMAPI catalogue declares", () => {
    const catalog = JSON.parse(
      readFileSync(new URL("../../../apps/web/public/catalog/android.json", import.meta.url), "utf8"),
    ) as { collections: Array<{ properties?: CatalogNode[] }> };
    const enums = new Map<string, Set<string>>();

    type CatalogNode = {
      readonly address?: string;
      readonly enum?: ReadonlyArray<{ readonly value: string }>;
      readonly children?: ReadonlyArray<CatalogNode>;
    };

    const walk = (node: CatalogNode) => {
      if (node.address && node.enum)
        enums.set(node.address, new Set(node.enum.map((entry) => entry.value)));

      for (const child of node.children ?? []) walk(child);
    };

    for (const collection of catalog.collections)
      for (const property of collection.properties ?? []) walk(property);

    const policy = compile([
      {
        kind: "mttx.android.policy.enums",
        data: {
          policy: {
            crossProfilePolicies: {
              crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
              crossProfileDataSharing: "DATA_SHARING_FROM_WORK_TO_PERSONAL_DISALLOWED",
            },
          },
        },
      },
      allProtections,
    ]);
    const cross = policy.crossProfilePolicies as Schema.JsonObject;
    const password = (policy.passwordPolicies as Array<Schema.JsonObject>)[0]!;

    const emitted: Array<readonly [string, Schema.Json]> = [
      ["crossProfilePolicies.crossProfileCopyPaste", cross.crossProfileCopyPaste],
      ["crossProfilePolicies.crossProfileDataSharing", cross.crossProfileDataSharing],
      ["passwordPolicies[0].passwordScope", password.passwordScope],
      ["passwordPolicies[0].unifiedLockSettings", password.unifiedLockSettings],
      ["passwordPolicies[0].passwordQuality", password.passwordQuality],
      ["encryptionPolicy", policy.encryptionPolicy],
    ];

    for (const [address, value] of emitted) {
      expect(typeof value, address).toBe("string");
      expect(enums.get(address), address).toBeDefined();
      expect(enums.get(address)?.has(value as string), `${address} = ${String(value)}`).toBe(
        true,
      );
    }
  });
});
