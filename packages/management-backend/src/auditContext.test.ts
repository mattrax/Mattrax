import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import {
  AppleFailureReport,
  AuditContext,
  CheckinScope,
  WindowsDiscoveryRequest,
  WindowsEnrollmentRequest,
  WindowsFailureReport,
  WindowsManagementScope,
} from "./index.js";

const discovery = {
  requestVersion: "5.0",
  deviceType: "Windows",
  applicationVersion: "10.0",
  osEdition: 10,
  authPolicies: [],
  mdmOrigin: { url: "https://mdm.example.com" },
};

const management = {
  deviceId: "device-1",
  mdmOrigin: { url: "https://mdm.example.com" },
};

describe("AuditContext", () => {
  it("keeps both audit fields optional", () => {
    expect(Schema.decodeUnknownSync(AuditContext)({})).toEqual({});
    expect(
      Schema.decodeUnknownSync(AuditContext)({
        clientIp: "203.0.113.5",
        userAgent: "MDM/1.0",
      }),
    ).toEqual({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
  });

  it("is embedded in both Apple check-in scopes", () => {
    const origin = { url: "https://mdm.example.com" };
    const device = Schema.decodeUnknownSync(CheckinScope)({
      _tag: "device",
      udid: "udid-1",
      mdmOrigin: origin,
      clientIp: "203.0.113.5",
      userAgent: "MDM/1.0",
    });
    const user = Schema.decodeUnknownSync(CheckinScope)({
      _tag: "user",
      udid: "udid-1",
      userId: "user-1",
      source: "user-channel",
      mdmOrigin: origin,
      clientIp: "203.0.113.5",
      userAgent: "MDM/1.0",
    });

    expect(device).toMatchObject({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
    expect(user).toMatchObject({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
  });

  it("is embedded in Windows discovery and management scopes", () => {
    expect(Schema.decodeUnknownSync(WindowsDiscoveryRequest)(discovery)).toMatchObject({
      requestVersion: "5.0",
    });
    expect(
      Schema.decodeUnknownSync(WindowsDiscoveryRequest)({
        ...discovery,
        clientIp: "203.0.113.5",
        userAgent: "MDM/1.0",
      }),
    ).toMatchObject({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
    expect(Schema.decodeUnknownSync(WindowsManagementScope)(management)).toMatchObject({
      deviceId: "device-1",
    });
  });

  it("is embedded in Windows enrollment and failure reports", () => {
    const enrollment = Schema.decodeUnknownSync(WindowsEnrollmentRequest)({
      authToken: "token",
      csr: "csr",
      context: {},
      mdmOrigin: { url: "https://mdm.example.com" },
      clientIp: "203.0.113.5",
      userAgent: "MDM/1.0",
    });
    const windowsFailure = Schema.decodeUnknownSync(WindowsFailureReport)({
      phase: "policy",
      code: "missing_token",
      message: "The tenant token was missing.",
      clientIp: "203.0.113.5",
      userAgent: "MDM/1.0",
    });
    const appleFailure = Schema.decodeUnknownSync(AppleFailureReport)({
      code: "invalid_plist",
      message: "The body was not a plist.",
      clientIp: "203.0.113.5",
      userAgent: "MDM/1.0",
    });

    expect(enrollment).toMatchObject({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
    expect(windowsFailure).toMatchObject({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
    expect(appleFailure).toMatchObject({ clientIp: "203.0.113.5", userAgent: "MDM/1.0" });
  });
});
