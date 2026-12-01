import { describe, expect, it } from "vitest";
import {
  APP_PROTECTION_CONFIGURATION_KIND,
  APP_PROTECTION_PLATFORM_SUPPORT,
  androidAppProtectionPolicy,
  appProtectionConfigurationProblem,
  appProtectionEnabled,
  appProtectionPlatformConfigured,
  appleAppProtectionPayload,
  describeAppProtection,
  parseAppProtectionPolicy,
} from "./appProtection.js";

describe("app protection policy", () => {
  it("compiles every Android setting into one AMAPI fragment", () => {
    expect(
      androidAppProtectionPolicy({
        blockCopyPaste: true,
        blockSaveAs: true,
        requireWorkProfileLock: true,
        encryptWorkData: true,
      }),
    ).toEqual({
      crossProfilePolicies: {
        crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
        crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
      },
      passwordRequirements: {
        passwordScope: "SCOPE_PROFILE",
        unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
        passwordQuality: "SOMETHING",
      },
      encryptionPolicy: "ENABLED_WITH_PASSWORD",
    });
  });

  it("only emits the Android settings that were turned on", () => {
    expect(androidAppProtectionPolicy({ blockCopyPaste: true })).toEqual({
      crossProfilePolicies: {
        crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
      },
    });
    expect(androidAppProtectionPolicy({ requireWorkProfileLock: true })).toEqual({
      passwordRequirements: {
        passwordScope: "SCOPE_PROFILE",
        unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
        passwordQuality: "SOMETHING",
      },
    });
  });

  it("never emits an empty Android fragment", () => {
    expect(androidAppProtectionPolicy({})).toBeNull();
    expect(androidAppProtectionPolicy({ encryptWorkData: false })).toBeNull();
  });

  it("maps managed open-in and copy/paste onto Apple restrictions", () => {
    expect(appleAppProtectionPayload({ blockCopyPaste: true })).toEqual({
      allowOpenFromManagedToUnmanaged: false,
      allowOpenFromUnmanagedToManaged: false,
      requireManagedPasteboard: true,
    });

    expect(appleAppProtectionPayload({ blockSaveAs: true })).toEqual({
      allowOpenFromManagedToUnmanaged: false,
    });

    expect(appleAppProtectionPayload({ blockCopyPaste: true, blockSaveAs: true })).toEqual({
      allowOpenFromManagedToUnmanaged: false,
      allowOpenFromUnmanagedToManaged: false,
      requireManagedPasteboard: true,
    });
  });

  it("does not claim an Apple payload for Android-only settings", () => {
    expect(
      appleAppProtectionPayload({ requireWorkProfileLock: true, encryptWorkData: true }),
    ).toBeNull();
  });

  it("recognises enabled policies and summarises them", () => {
    const policy = parseAppProtectionPolicy({ blockCopyPaste: true, blockSaveAs: true });

    expect(policy).toBeDefined();
    expect(appProtectionEnabled(policy!)).toBe(true);
    expect(describeAppProtection(policy!)).toBe(
      "Block copy/paste into personal apps · Block save-as and open-in to personal apps",
    );
    expect(describeAppProtection(parseAppProtectionPolicy({})!)).toBe("No protections enabled");
  });

  it("validates the configuration shape and scope", () => {
    expect(
      appProtectionConfigurationProblem({ blockCopyPaste: true }, "device"),
    ).toBeUndefined();
    expect(appProtectionConfigurationProblem(null)).toContain("must be an object");
    expect(appProtectionConfigurationProblem({ blockCopyPaste: "yes" })).toContain(
      "must be a boolean",
    );
    expect(appProtectionConfigurationProblem({}, "user")).toContain("device policy");
    expect(appProtectionConfigurationProblem({})).toContain("at least one");
  });

  it("reports only the enforceable platforms as receiving settings", () => {
    const policy = parseAppProtectionPolicy({
      blockCopyPaste: true,
      requireWorkProfileLock: true,
    })!;

    expect(appProtectionPlatformConfigured("android", policy)).toBe(true);
    expect(appProtectionPlatformConfigured("apple", policy)).toBe(true);
    expect(appProtectionPlatformConfigured("windows", policy)).toBe(false);

    expect(appProtectionPlatformConfigured("apple", { blockCopyPaste: false })).toBe(false);
  });

  it("states the limits of each platform", () => {
    expect(APP_PROTECTION_PLATFORM_SUPPORT.apple.features.requireWorkProfileLock.status).toBe(
      "unsupported",
    );
    expect(APP_PROTECTION_PLATFORM_SUPPORT.apple.features.encryptWorkData.status).toBe("inherent");
    expect(APP_PROTECTION_PLATFORM_SUPPORT.android.features.requireWorkProfileLock.status).toBe(
      "supported",
    );

    for (const feature of [
      "blockCopyPaste",
      "blockSaveAs",
      "requireWorkProfileLock",
      "encryptWorkData",
    ] as const) {
      expect(APP_PROTECTION_PLATFORM_SUPPORT.windows.features[feature].status).toBe("unsupported");
    }
  });

  it("uses the shared configuration kind", () => {
    expect(APP_PROTECTION_CONFIGURATION_KIND).toBe("mttx.appProtection");
  });
});
