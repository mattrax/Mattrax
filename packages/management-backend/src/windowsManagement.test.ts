import { describe, expect, it } from "vitest";
import { Option, Schema } from "effect";
import {
  MdmOrigin,
  WindowsEnrollmentRequest,
  WindowsManagementRequest,
  WindowsManagementScope,
} from "./index.js";

const base = {
  sessionID: "1",
  msgID: "2",
  source: "device-1",
  target: "https://mdm.example.com",
  statuses: [],
  alerts: [],
};

const entry = {
  cmdID: "2",
  msgRef: "1",
  cmdRef: "3",
  cmd: "Get",
  data: "200",
  items: [
    {
      source: { locURI: "./DevDetail/SwV" },
      target: { locURI: "./DevDetail/SwV" },
      meta: { format: "chr", type: "text/plain" },
      data: "10.0.19045.3803",
    },
  ],
};

const decode = Schema.decodeUnknownSync(WindowsManagementRequest);
const decodeOption = Schema.decodeUnknownOption(WindowsManagementRequest);

describe("WindowsManagementRequest", () => {
  it("decodes valid Status, Alert and Results entries", () => {
    const decoded = decode({
      ...base,
      statuses: [entry],
      alerts: [{ cmdID: "3", data: "1226" }],
      results: [entry],
    });

    expect(decoded.statuses).toEqual([entry]);
    expect(decoded.alerts).toEqual([{ cmdID: "3", data: "1226" }]);
    expect(decoded.results).toEqual([entry]);
  });

  it("rejects a Status entry without a CmdID", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          statuses: [{ cmdRef: "3", data: "200" }],
        }),
      ),
    ).toBe(true);
  });

  it("rejects non-string CmdRef and Data values", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          statuses: [{ cmdID: "2", cmdRef: 3, data: 200 }],
        }),
      ),
    ).toBe(true);
  });

  it("rejects an Item whose target has no LocURI", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          alerts: [{ cmdID: "3", items: [{ target: {} }] }],
        }),
      ),
    ).toBe(true);
  });

  it("rejects a non-array Status block", () => {
    expect(
      Option.isNone(
        decodeOption({
          ...base,
          statuses: { cmdID: "2" },
        }),
      ),
    ).toBe(true);
  });
});

describe("Windows identity schemas", () => {
  const origin = new MdmOrigin({ url: "https://test.mattrax.app" });

  it("round-trips optional trusted identity proof in the enrollment request schema", () => {
    const input = {
      authToken: "token",
      csr: "csr",
      deviceId: "device-1",
      context: { DeviceID: "device-1" },
      mdmOrigin: origin,
      identityCertificate: "CN=device-1,OU=org-1",
      identityCertificateSerial: "abcd",
      identityCertificateDerBase64: "ZGVy",
    };
    const decoded = Schema.decodeUnknownSync(WindowsEnrollmentRequest)(input);

    expect(decoded).toEqual(input);
    expect(Schema.encodeSync(WindowsEnrollmentRequest)(decoded)).toEqual(input);

    const {
      identityCertificate: _certificate,
      identityCertificateSerial: _serial,
      identityCertificateDerBase64: _der,
      ...firstEnrollment
    } = input;
    expect(Schema.decodeUnknownSync(WindowsEnrollmentRequest)(firstEnrollment)).toEqual(
      firstEnrollment,
    );
  });

  it("round-trips verified DER identity in the management scope schema", () => {
    const input = {
      deviceId: "device-1",
      identityCertificate: "CN=device-1,OU=org-1",
      identityCertificateSerial: "abcd",
      identityCertificateDerBase64: "ZGVy",
      mdmOrigin: origin,
    };
    const decoded = Schema.decodeUnknownSync(WindowsManagementScope)(input);

    expect(decoded).toEqual(input);
    expect(Schema.encodeSync(WindowsManagementScope)(decoded)).toEqual(input);
  });
});
