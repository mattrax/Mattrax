import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import {
  AppleReturnToServiceResponse,
  DdmDeclarationItemsResponse,
  DdmTokensResponse,
  appleReturnToServiceResponse,
  ddmDeclarationItemsResponse,
  ddmTokensResponse,
} from "../schema.js";

describe("DDM wire shapes", () => {
  it("maps canonical declaration tokens onto Apple's SyncTokens keys", () => {
    const response = ddmTokensResponse({ declarationsToken: "TOKEN" }, "2026-01-01T00:00:00Z");

    expect(response).toEqual({
      SyncTokens: { DeclarationsToken: "TOKEN", Timestamp: "2026-01-01T00:00:00Z" },
    });
    expect(Schema.decodeUnknownSync(DdmTokensResponse)(response)).toEqual(response);
  });

  it("serialises every canonical declaration category and item field", () => {
    const response = ddmDeclarationItemsResponse(
      {
        activations: [{ identifier: "act-1", serverToken: "tok-1" }],
        configurations: [{ identifier: "cfg-1", serverToken: "tok-2" }],
        assets: [{ identifier: "asset-1", serverToken: "tok-3" }],
        management: [{ identifier: "mgmt-1", serverToken: "tok-4" }],
      },
      "TOKEN",
    );

    expect(response).toEqual({
      Declarations: {
        Activations: [{ Identifier: "act-1", ServerToken: "tok-1" }],
        Configurations: [{ Identifier: "cfg-1", ServerToken: "tok-2" }],
        Assets: [{ Identifier: "asset-1", ServerToken: "tok-3" }],
        Management: [{ Identifier: "mgmt-1", ServerToken: "tok-4" }],
      },
      DeclarationsToken: "TOKEN",
    });
    expect(Schema.decodeUnknownSync(DdmDeclarationItemsResponse)(response)).toEqual(response);
  });

  it("omits return-to-service payloads and the diagnostic reason when disabled", () => {
    const response = appleReturnToServiceResponse({
      enabled: false,
      reason: "not configured",
    });

    expect(response).toEqual({ Enabled: false });
    expect(Schema.decodeUnknownSync(AppleReturnToServiceResponse)(response)).toEqual(response);
  });

  it("maps return-to-service payloads as data and never sends the reason", () => {
    const response = appleReturnToServiceResponse({
      enabled: true,
      wifiProfileData: new Uint8Array([1, 2, 3]),
      bootstrapToken: new Uint8Array([4, 5, 6]),
      reason: "diagnostics only",
    });

    expect(response).toEqual({
      Enabled: true,
      WiFiProfileData: new Uint8Array([1, 2, 3]),
      BootstrapToken: new Uint8Array([4, 5, 6]),
    });
    expect(response).not.toHaveProperty("Reason");
    expect(Schema.decodeUnknownSync(AppleReturnToServiceResponse)(response)).toEqual(response);
  });
});
