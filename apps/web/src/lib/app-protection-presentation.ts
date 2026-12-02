import { APP_PROTECTION_PLATFORM_SUPPORT } from "@mattrax/enterprise-domain/client";
import type {
  AppProtectionFeature,
  AppProtectionFeatureSupport,
} from "@mattrax/enterprise-domain/client";

/** Operator-facing wording for one platform's enforcement level. */
export const appProtectionStatusLabel = (support: AppProtectionFeatureSupport): string =>
  support.status === "supported"
    ? "enforced"
    : support.status === "inherent"
      ? "already provided"
      : "not supported";

/** One-line Android/Apple/Windows status for a feature in the policy editor. */
export const appProtectionFeatureStatusLine = (feature: AppProtectionFeature): string => {
  const apple = APP_PROTECTION_PLATFORM_SUPPORT.apple.features[feature];
  const android = APP_PROTECTION_PLATFORM_SUPPORT.android.features[feature];
  const windows = APP_PROTECTION_PLATFORM_SUPPORT.windows.features[feature];

  return `Android: ${appProtectionStatusLabel(android)} · Apple: ${appProtectionStatusLabel(apple)}${apple.reason ? ` (${apple.reason})` : ""} · Windows: ${appProtectionStatusLabel(windows)}`;
};
