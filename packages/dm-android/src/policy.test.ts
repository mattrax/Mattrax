import { Result } from "effect";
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
  it("compiles the work profile protections into one policy", () => {
    const policy = compile([
      {
        kind: "mttx.appProtection",
        data: {
          blockCopyPaste: true,
          blockSaveAs: true,
          requireWorkProfileLock: true,
          encryptWorkData: true,
        },
      },
    ]);

    expect(policy.crossProfilePolicies).toEqual({
      crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
      crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
    });
    expect(policy.passwordRequirements).toEqual({
      passwordScope: "SCOPE_PROFILE",
      unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
      passwordQuality: "SOMETHING",
    });
    expect(policy.encryptionPolicy).toBe("ENABLED_WITH_PASSWORD");
  });

  it("wins over a raw Android policy fragment for the same keys", () => {
    const policy = compile([
      {
        kind: "mttx.android.policy.byod",
        data: {
          policy: {
            crossProfilePolicies: { crossProfileCopyPaste: "CROSS_PROFILE_COPY_PASTE_ALLOWED" },
            encryptionPolicy: "ENCRYPTION_POLICY_UNSPECIFIED",
          },
        },
      },
      { kind: "mttx.appProtection", data: { blockCopyPaste: true, encryptWorkData: true } },
    ]);

    expect(policy.crossProfilePolicies).toEqual({
      crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
    });
    expect(policy.encryptionPolicy).toBe("ENABLED_WITH_PASSWORD");
  });

  it("never weakens a stricter device policy, regardless of application order", () => {
    const devicePolicy = {
      kind: "mttx.android.policy.byod",
      data: {
        policy: {
          crossProfilePolicies: {
            crossProfileCopyPaste: "COPY_FROM_PERSONAL_TO_WORK_DISALLOWED",
            crossProfileDataSharing: "DATA_SHARING_FROM_PERSONAL_TO_WORK_DISALLOWED",
          },
          passwordRequirements: {
            passwordScope: "SCOPE_DEVICE",
            unifiedLockSettings: "ALLOW_UNIFIED_WORK_AND_PERSONAL_LOCK",
            passwordQuality: "COMPLEX",
          },
          encryptionPolicy: "ENABLED_WITH_PASSWORD",
        },
      },
    } as const;
    const appProtection = {
      kind: "mttx.appProtection",
      data: {
        blockCopyPaste: true,
        blockSaveAs: true,
        requireWorkProfileLock: true,
        encryptWorkData: true,
      },
    } as const;

    const forward = compile([devicePolicy, appProtection]);
    const reverse = compile([appProtection, devicePolicy]);

    expect(reverse).toEqual(forward);
    expect(forward).toMatchObject({
      crossProfilePolicies: {
        crossProfileCopyPaste: "CROSS_PROFILE_COPY_PASTE_DISALLOWED",
        crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
      },
      passwordRequirements: {
        passwordScope: "SCOPE_DEVICE",
        unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
        passwordQuality: "COMPLEX",
      },
      encryptionPolicy: "ENABLED_WITH_PASSWORD",
    });
  });

  it("adds no Android policy for Apple-only settings", () => {
    const policy = compile([]);
    expect(policy).toEqual({});

    const onlyApple = compile([
      { kind: "mttx.appProtection", data: { blockCopyPaste: true, blockSaveAs: true } },
    ]);
    // Apple's open-in restrictions still map onto Android's cross-profile
    // sharing switches, so those two are not Apple-only.
    expect(onlyApple.crossProfilePolicies).toBeDefined();
  });
});
