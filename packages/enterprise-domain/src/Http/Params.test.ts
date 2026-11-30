import { DeviceId, PolicyId, TenantId, TokenId } from "@mattrax/crypto";
import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { PatchPolicyAssignmentsRequest } from "../Policy.js";
import { TenantTokenParam } from "./Params.js";

describe("branded entity ids at the HTTP boundary", () => {
  it("keeps the wire value while narrowing route params to their entity kind", () => {
    const tenantId = TenantId.make();
    const tokenId = TokenId.make();
    const decode = Schema.decodeUnknownSync(Schema.Struct(TenantTokenParam));

    const params = decode({ tenantId, tokenId });

    expect(params.tenantId).toBe(tenantId);
    expect(params.tokenId).toBe(tokenId);

    // Compile-time: the decoded fields carry their kind, not a bare string.
    const tenant: TenantId = params.tenantId;
    const token: TokenId = params.tokenId;
    expect([tenant, token]).toEqual([tenantId, tokenId]);
  });

  it("still accepts legacy unprefixed route segments", () => {
    const decode = Schema.decodeUnknownSync(Schema.Struct(TenantTokenParam));

    expect(decode({ tenantId: "tenant-1", tokenId: "token-1" })).toEqual({
      tenantId: "tenant-1",
      tokenId: "token-1",
    });
  });

  it("rejects a policy id where a device assignment is required", () => {
    const decode = Schema.decodeUnknownSync(PatchPolicyAssignmentsRequest);
    const device = DeviceId.make();

    expect(decode({ assign: [device] }).assign).toEqual([device]);
    expect(() => decode({ assign: [PolicyId.make()] })).toThrow();
  });
});
