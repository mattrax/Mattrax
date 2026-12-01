/**
 * Readiness shown beside each enrollment platform switch.
 *
 * A platform's status is derived from the switch plus the connection it
 * depends on, so the settings page states each fact once and the precedence is
 * testable without rendering the route.
 */
export type EnrollmentStatusTone = "neutral" | "success" | "warning";

export type EnrollmentPlatformStatus = {
  readonly label: string;
  readonly tone: EnrollmentStatusTone;
};

export const appleEnrollmentStatus = (input: {
  readonly enabled: boolean;
  readonly apns: { readonly configured: boolean } | undefined;
  readonly apnsFailed?: boolean;
}): EnrollmentPlatformStatus => {
  if (!input.enabled) return { label: "Disabled", tone: "neutral" };

  if (input.apns)
    return input.apns.configured
      ? { label: "Ready", tone: "success" }
      : { label: "APNs setup required", tone: "warning" };

  if (input.apnsFailed) return { label: "Push status unavailable", tone: "warning" };

  return { label: "Checking…", tone: "neutral" };
};

export const windowsEnrollmentStatus = (input: {
  readonly enabled: boolean;
}): EnrollmentPlatformStatus =>
  input.enabled ? { label: "Ready", tone: "success" } : { label: "Disabled", tone: "neutral" };

export const androidEnrollmentStatus = (input: {
  readonly enabled: boolean;
  readonly enrollment?: { readonly androidAvailable?: boolean } | undefined;
  readonly enrollmentFailed?: boolean;
  readonly androidEnterprise?: { readonly configured?: boolean } | undefined;
}): EnrollmentPlatformStatus => {
  if (!input.enabled) return { label: "Disabled", tone: "neutral" };

  if (input.enrollment) {
    if (input.enrollment.androidAvailable) return { label: "Ready", tone: "success" };

    return input.androidEnterprise?.configured
      ? { label: "Not connected", tone: "warning" }
      : { label: "Not configured", tone: "warning" };
  }

  if (input.enrollmentFailed) return { label: "Status unavailable", tone: "warning" };

  return { label: "Checking…", tone: "neutral" };
};
