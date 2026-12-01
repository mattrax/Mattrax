import { describe, expect, it } from "vitest";
import {
  androidEnrollmentStatus,
  appleEnrollmentStatus,
  windowsEnrollmentStatus,
} from "./enrollment-settings";

describe("enrollment platform status", () => {
  it("keeps a disabled platform disabled even while its dependency is unknown", () => {
    expect(
      appleEnrollmentStatus({ enabled: false, apns: undefined, apnsFailed: true }),
    ).toEqual({ label: "Disabled", tone: "neutral" });
    expect(androidEnrollmentStatus({ enabled: false, enrollment: undefined })).toEqual({
      label: "Disabled",
      tone: "neutral",
    });
    expect(windowsEnrollmentStatus({ enabled: false })).toEqual({
      label: "Disabled",
      tone: "neutral",
    });
  });

  it("separates pending push setup from a missing configuration", () => {
    expect(appleEnrollmentStatus({ enabled: true, apns: undefined })).toEqual({
      label: "Checking…",
      tone: "neutral",
    });
    expect(
      appleEnrollmentStatus({ enabled: true, apns: { configured: false } }),
    ).toEqual({ label: "APNs setup required", tone: "warning" });
    expect(appleEnrollmentStatus({ enabled: true, apns: { configured: true } })).toEqual({
      label: "Ready",
      tone: "success",
    });
  });

  it("does not leave a chip checking forever when the query fails", () => {
    expect(
      appleEnrollmentStatus({ enabled: true, apns: undefined, apnsFailed: true }),
    ).toEqual({ label: "Push status unavailable", tone: "warning" });
    expect(androidEnrollmentStatus({ enabled: true, enrollment: undefined, enrollmentFailed: true })).toEqual({
      label: "Status unavailable",
      tone: "warning",
    });
  });

  it("distinguishes a ready Android tenant from setup that is unfinished", () => {
    expect(
      androidEnrollmentStatus({
        enabled: true,
        enrollment: { androidAvailable: true },
        androidEnterprise: { configured: true },
      }),
    ).toEqual({ label: "Ready", tone: "success" });
    expect(
      androidEnrollmentStatus({
        enabled: true,
        enrollment: { androidAvailable: false },
        androidEnterprise: { configured: true },
      }),
    ).toEqual({ label: "Not connected", tone: "warning" });
    expect(
      androidEnrollmentStatus({
        enabled: true,
        enrollment: { androidAvailable: false },
        androidEnterprise: { configured: false },
      }),
    ).toEqual({ label: "Not configured", tone: "warning" });
  });
});
