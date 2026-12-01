import { AccountId, TenantId } from "@mattrax/crypto";
import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { MeResponse } from "./Tenant.ts";

const me = () => ({
  account: {
    id: AccountId.fromParam("account-1"),
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    mfaEnabled: false,
    totpEnabled: false,
    passkeyEnabled: false,
    mfaRequired: false,
  },
  tenants: [
    {
      id: TenantId.fromParam("tn_tenant-1"),
      name: "Acme",
      slug: "acme",
      role: "owner",
      roleName: "Owner",
      roleKind: "built-in",
      permissions: ["tenant.read"],
    },
  ],
});

describe("me response", () => {
  it("decodes the account and tenant shell", () => {
    expect(Schema.decodeUnknownSync(MeResponse)(me()).account.id).toBe("account-1");
  });

  it("rejects a tenant missing a required contract field", () => {
    const withoutRoleName = me();

    delete (withoutRoleName.tenants[0] as { roleName?: string }).roleName;

    expect(() => Schema.decodeUnknownSync(MeResponse)(withoutRoleName)).toThrow();
  });
});
