import { describe, expect, it } from "vitest";
import { APP_PROTECTION_PLATFORM_SUPPORT } from "@mattrax/enterprise-domain/client";
import {
  appProtectionFeatureStatusLine,
  appProtectionStatusLabel,
} from "./app-protection-presentation";

describe("app protection presentation", () => {
  it("labels inherent, supported and unsupported platform features honestly", () => {
    expect(
      appProtectionStatusLabel(
        APP_PROTECTION_PLATFORM_SUPPORT.android.features.blockCopyPaste,
      ),
    ).toBe("already provided");
    expect(
      appProtectionStatusLabel(
        APP_PROTECTION_PLATFORM_SUPPORT.android.features.requireWorkProfileLock,
      ),
    ).toBe("enforced");
    expect(
      appProtectionStatusLabel(
        APP_PROTECTION_PLATFORM_SUPPORT.windows.features.blockCopyPaste,
      ),
    ).toBe("not supported");
  });

  it("does not claim Android enforces an inherent setting", () => {
    const line = appProtectionFeatureStatusLine("blockCopyPaste");

    expect(line).toContain("Android: already provided");
    expect(line).toContain("Apple: enforced");
    expect(line).toContain("Windows: not supported");
    expect(line).not.toContain("Android: enforced");
  });

  it("renders each platform from the shared support map", () => {
    expect(appProtectionFeatureStatusLine("requireWorkProfileLock")).toContain(
      "Android: enforced",
    );
    expect(appProtectionFeatureStatusLine("encryptWorkData")).toContain(
      "Apple: already provided",
    );
  });
});
