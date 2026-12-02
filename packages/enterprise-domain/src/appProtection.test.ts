import { describe, expect, it } from "vitest";
import {
  APPLE_APP_PROTECTION_MINIMUM_OS,
  APP_PROTECTION_CONFIGURATION_KIND,
  APP_PROTECTION_PLATFORM_SUPPORT,
  androidAppProtectionPolicy,
  appProtectionConfigurationProblem,
  appProtectionEnabled,
  appProtectionPlatformConfigured,
  appleAppProtectionPayload,
  describeAppProtection,
  mergeAndroidAppProtectionPolicy,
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
        crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
      },
      passwordPolicies: [
        {
          passwordScope: "SCOPE_PROFILE",
          unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
          passwordQuality: "SOMETHING",
        },
      ],
      encryptionPolicy: "ENABLED_WITH_PASSWORD",
    });
  });

  it("only emits the Android settings that were turned on", () => {
    // COPY_FROM_WORK_TO_PERSONAL_DISALLOWED is AMAPI's default, so the policy
    // adds nothing for blockCopyPaste.
    expect(androidAppProtectionPolicy({ blockCopyPaste: true })).toBeNull();
    expect(androidAppProtectionPolicy({ blockSaveAs: true })).toEqual({
      crossProfilePolicies: {
        crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
      },
    });
    expect(androidAppProtectionPolicy({ requireWorkProfileLock: true })).toEqual({
      passwordPolicies: [
        {
          passwordScope: "SCOPE_PROFILE",
          unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
          passwordQuality: "SOMETHING",
        },
      ],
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
    expect(appProtectionConfigurationProblem({ blockCopyPaste: true }, "device")).toBeUndefined();
    expect(appProtectionConfigurationProblem(null)).toContain("must be an object");
    expect(appProtectionConfigurationProblem({ blockCopyPaste: "yes" })).toContain(
      "must be a boolean",
    );
    expect(appProtectionConfigurationProblem({}, "user")).toContain("device policy");
    expect(appProtectionConfigurationProblem({})).toContain("at least one");
  });

  it("rejects unknown settings instead of stripping them at save", () => {
    const problem = appProtectionConfigurationProblem({
      blockCopyPaste: true,
      pin: "1234",
      conditionalLaunch: true,
    });

    expect(problem).toContain('unknown settings "pin", "conditionalLaunch"');
    expect(problem).toContain("need an app SDK");
  });

  it("uses the User Enrollment OS floor for the Apple projection", () => {
    expect(APPLE_APP_PROTECTION_MINIMUM_OS).toBe("13.0");
  });

  describe("stricter-wins merge", () => {
    const device = {
      passwordPolicies: [
        {
          passwordScope: "SCOPE_DEVICE",
          passwordQuality: "COMPLEX",
          passwordMinimumLength: 12,
        },
      ],
      encryptionPolicy: "ENABLED_WITHOUT_PASSWORD",
      crossProfilePolicies: {
        crossProfileCopyPaste: "CROSS_PROFILE_COPY_PASTE_ALLOWED",
        crossProfileDataSharing: "DATA_SHARING_FROM_WORK_TO_PERSONAL_DISALLOWED",
        crossProfileIntentFilters: [],
      },
    };
    const protection = androidAppProtectionPolicy({
      blockCopyPaste: true,
      blockSaveAs: true,
      requireWorkProfileLock: true,
      encryptWorkData: true,
    })!;

    it("leaves the device passcode and adds a separate profile lock", () => {
      expect(mergeAndroidAppProtectionPolicy(device, protection)).toMatchObject({
        // The device-scoped policy is never mutated to carry a profile-only
        // unifiedLockSettings (AMAPI rejects that combination).
        passwordPolicies: [
          {
            passwordScope: "SCOPE_DEVICE",
            passwordQuality: "COMPLEX",
            passwordMinimumLength: 12,
          },
          {
            passwordScope: "SCOPE_PROFILE",
            unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
            passwordQuality: "SOMETHING",
          },
        ],
        encryptionPolicy: "ENABLED_WITH_PASSWORD",
        crossProfilePolicies: {
          // blockCopyPaste is Android's default, so app protection does not
          // emit a copy/paste switch and the device policy value survives.
          crossProfileCopyPaste: "CROSS_PROFILE_COPY_PASTE_ALLOWED",
          crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED",
          crossProfileIntentFilters: [],
        },
      });
      expect("passwordRequirements" in device).toBe(false);
    });

    it("keeps a stricter same-scope profile policy and adds the work lock", () => {
      const profileDevice = {
        passwordPolicies: [
          {
            passwordScope: "SCOPE_PROFILE",
            passwordQuality: "COMPLEX",
            passwordMinimumLength: 12,
          },
        ],
      };

      expect(mergeAndroidAppProtectionPolicy(profileDevice, protection)).toMatchObject({
        passwordPolicies: [
          {
            passwordScope: "SCOPE_PROFILE",
            passwordQuality: "COMPLEX",
            passwordMinimumLength: 12,
            unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
          },
        ],
      });
    });

    it("normalises an omitted passwordScope instead of adding a duplicate profile entry", () => {
      const merged = mergeAndroidAppProtectionPolicy(
        {
          passwordPolicies: [{ passwordQuality: "COMPLEX", passwordMinimumLength: 12 }],
        },
        protection,
      );

      expect(merged.passwordPolicies).toEqual([
        {
          passwordScope: "SCOPE_PROFILE",
          passwordQuality: "COMPLEX",
          passwordMinimumLength: 12,
          unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
        },
      ]);
    });

    it("produces the same policy when the protection is applied first", () => {
      const forward = mergeAndroidAppProtectionPolicy(device, protection);
      const reverse = mergeAndroidAppProtectionPolicy(protection, device);

      expect(reverse).toEqual(forward);
    });

    it("never disables a stricter control for a missing protection field", () => {
      const merged = mergeAndroidAppProtectionPolicy(device, {
        crossProfilePolicies: {
          crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
        },
      });

      expect(merged).toMatchObject({
        passwordPolicies: device.passwordPolicies,
        encryptionPolicy: "ENABLED_WITHOUT_PASSWORD",
        crossProfilePolicies: {
          crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED",
        },
      });
    });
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

    // Android's work profile already blocks copy from work to personal, so
    // that setting adds no switch and must not be reported as configured.
    expect(appProtectionPlatformConfigured("android", { blockCopyPaste: true })).toBe(false);
    expect(appProtectionPlatformConfigured("apple", { blockCopyPaste: true })).toBe(true);
  });

  it("states the limits of each platform", () => {
    expect(APP_PROTECTION_PLATFORM_SUPPORT.apple.features.requireWorkProfileLock.status).toBe(
      "unsupported",
    );
    expect(APP_PROTECTION_PLATFORM_SUPPORT.apple.features.encryptWorkData.status).toBe("inherent");
    expect(APP_PROTECTION_PLATFORM_SUPPORT.android.features.requireWorkProfileLock.status).toBe(
      "supported",
    );
    expect(APP_PROTECTION_PLATFORM_SUPPORT.android.features.blockCopyPaste.status).toBe("inherent");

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
