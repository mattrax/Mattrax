import { createComponent } from "solid-js";
import { renderToString } from "@solidjs/web";
import { describe, expect, it } from "vitest";
import type {
  AndroidEnrollment,
  EnrollmentResponse,
  PlatformEnrollment,
  WindowsEnrollment,
} from "@mattrax/enterprise-domain/client";
import EnrollmentOptions from "./enrollment-platforms";

const enrollment = (input: {
  apple?: PlatformEnrollment;
  windows?: WindowsEnrollment;
  android?: AndroidEnrollment;
  brandColor?: string;
}): Extract<EnrollmentResponse, { authenticated: true }> => ({
  name: "Test Tenant",
  branding: {
    displayName: "Test Tenant",
    logo: null,
    supportEmail: "help@example.com",
    brandColor: input.brandColor ?? "#1c1917",
  },
  authenticated: true,
  apple: { error: "Apple enrollment is disabled! Contact your administrator." },
  windows: { error: "Windows enrollment is disabled! Contact your administrator." },
  android: { error: "Android enrollment is disabled! Contact your administrator." },
  assetTag: false,
  ...input,
});

const renderOptions = (value: Extract<EnrollmentResponse, { authenticated: true }>) =>
  renderToString(() =>
    createComponent(EnrollmentOptions, {
      id: "enrollment-id",
      code: "secret code",
      brandColor: value.branding.brandColor,
      supportEmail: value.branding.supportEmail,
      enrollment: value,
    }),
  );

describe("enrollment platform panels", () => {
  it("renders an enabled Apple profile with its credential-bearing URL", () => {
    const html = renderOptions(enrollment({ apple: { profile: "plist" } }));

    expect(html).toContain("Enroll an Apple device");
    expect(html).toContain("Install Apple profile");
    expect(html).toContain(
      "/api/v1/enrollment/enrollment-id/apple.mobileconfig?code=secret%20code",
    );
    expect(html).toContain("Ready");
    expect(html).toContain('data-available="true"');
  });

  it("uses dark text on a light tenant brand colour", () => {
    const html = renderOptions(enrollment({ apple: { profile: "plist" }, brandColor: "#facc15" }));

    expect(html).toContain("--enroll-button-bg:#facc15");
    expect(html).toContain("--enroll-button-fg:black");
  });

  it("renders an enabled Windows discovery link and setup steps", () => {
    const html = renderOptions(
      enrollment({
        windows: {
          discoveryUrl: "https://mdm.example.com/mdm/windows/discovery?tenant=signed",
          tenantScoped: true,
          expiresAt: "2026-12-01T10:30:00.000Z",
        },
      }),
    );

    expect(html).toContain("Enroll a Windows device");
    expect(html).toContain("https://mdm.example.com/mdm/windows/discovery?tenant=signed");
    expect(html).toContain("Copy Windows discovery URL");
    expect(html).toContain("scoped to your organization");
    expect(html).toContain("UTC");
  });

  it.each(["work-profile", "fully-managed", "dedicated"] as const)(
    "renders the %s Android flow with a QR SVG and manual fallback",
    (provisioningMode) => {
      const token = "android-enrollment-token";
      const html = renderOptions(
        enrollment({
          android: {
            qrCode: JSON.stringify({ token }),
            enrollmentToken: token,
            provisioningMode,
            expiresAt: "2026-12-01T10:30:00.000Z",
          },
        }),
      );

      expect(html).toContain("Enroll an Android device");
      expect(html).toContain('aria-label="Android enrollment QR code"');
      expect(html).toContain("<svg");
      expect(html).toContain("afw#setup");
      expect(html).toContain(token);
      if (provisioningMode === "fully-managed") expect(html).toContain("company-owned device");
      if (provisioningMode === "dedicated") expect(html).toContain("set up this device for work");
      if (provisioningMode === "work-profile") expect(html).toContain("tap six times");
    },
  );

  it("keeps manual Android enrollment usable when no QR payload is returned", () => {
    const html = renderOptions(
      enrollment({
        android: {
          qrCode: null,
          enrollmentToken: "manual-token",
          provisioningMode: "work-profile",
        },
      }),
    );

    expect(html).toContain("Use the enrollment token below");
    expect(html).not.toContain('aria-label="Android enrollment QR code"');
    expect(html).toContain("manual-token");
  });

  it("explains disabled platforms instead of exposing dead actions", () => {
    const html = renderOptions(enrollment({}));

    expect(html).toContain("Apple enrollment is unavailable");
    expect(html).toContain("Windows enrollment is unavailable");
    expect(html).toContain("Android enrollment is unavailable");
    expect(html).toContain("or this organization has reached its device limit");
    expect(html).not.toContain("Install Apple profile");
    expect(html).not.toContain("Copy Windows discovery URL");
    expect(html).toContain('data-available="false"');
    expect(html).toContain("Contact your admin");
    // The notice is the only explanation, and the tab badge the only status
    // indicator: the old pane chip and generic erase paragraph are gone.
    expect(html).not.toContain("Ready to enroll");
    expect(html).not.toContain("You do not need to erase or reset your device");
    expect(html.match(/data-available=/g)).toHaveLength(3);
  });

  it("keeps the manual platform picker collapsed by default", () => {
    const html = renderOptions(enrollment({ apple: { profile: "plist" } }));

    expect(html).toContain("<details");
    expect(html).toContain("Setting up a different device?");
    expect(html).not.toContain("<details open");
    // The selected platform's instructions are still visible above the fold.
    expect(html).toContain("Enroll an Apple device");
    expect(html).toContain('role="tablist"');
  });

  it("uses a figure caption instead of labelling the code element directly", () => {
    const html = renderOptions(
      enrollment({
        windows: { discoveryUrl: "https://mdm.test/windows", tenantScoped: true },
      }),
    );

    expect(html).toContain("<figure");
    expect(html).toContain("<figcaption");
    expect(html).not.toContain('aria-labelledby="windows-discovery-label"');
    expect(html).toContain('id="windows-discovery-url"');
  });

  it("keeps every tab connected to a rendered panel", () => {
    const html = renderOptions(enrollment({}));

    for (const platform of ["apple", "windows", "android"]) {
      expect(html).toContain('id="enrollment-tab-' + platform + '"');
      expect(html).toContain('id="enrollment-panel-' + platform + '"');
      expect(html).toContain('aria-describedby="enrollment-tab-' + platform + '-status"');
      expect(html).toContain('aria-controls="enrollment-panel-' + platform + '"');
    }
  });
});
