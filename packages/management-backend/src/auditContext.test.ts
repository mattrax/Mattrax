import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import { AuditContext, WindowsDiscoveryRequest, WindowsManagementScope } from "./index.js";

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
});
