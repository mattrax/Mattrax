import { AccountId, RoleId } from "@mattrax/crypto";
import { describe, expect, it } from "vitest";
import {
  canChangeAdministratorRole,
  canRequestOwnershipTransfer,
  isBuiltInOwnerUser,
} from "./administrator-permissions";

const self = AccountId.fromParam("ac_self");
const other = AccountId.fromParam("ac_other");

const actor = {
  canWrite: true,
  isOwner: true,
  selfAccountId: self,
  hasPendingOwnershipTransfer: false,
};

describe("administrator permissions", () => {
  it("treats only the built-in owner role as owner authority", () => {
    expect(isBuiltInOwnerUser({ role: "owner", roleId: null })).toBe(true);
    expect(isBuiltInOwnerUser({ role: "member,owner", roleId: null })).toBe(true);
    expect(isBuiltInOwnerUser({ role: "owner", roleId: "role-1" })).toBe(false);
    expect(isBuiltInOwnerUser({ role: "member", roleId: null })).toBe(false);
  });

  it("never lets an administrator change their own role", () => {
    expect(
      canChangeAdministratorRole({ accountId: self, role: "member", roleId: null }, actor),
    ).toBe(false);
  });

  it("protects the owner role from non-owner actors and read-only members", () => {
    const owner = { accountId: AccountId.fromParam("ac_owner-2"), role: "owner", roleId: null };

    expect(canChangeAdministratorRole(owner, actor)).toBe(true);
    expect(canChangeAdministratorRole(owner, { ...actor, isOwner: false })).toBe(false);
    expect(canChangeAdministratorRole(owner, { ...actor, canWrite: false })).toBe(false);
  });

  it("allows a custom role to be changed without owner authority", () => {
    expect(
      canChangeAdministratorRole(
        { accountId: other, role: "member", roleId: RoleId.fromParam("rol_role-1") },
        { ...actor, isOwner: false },
      ),
    ).toBe(true);
  });

  it("only owners can request an ownership transfer", () => {
    expect(
      canRequestOwnershipTransfer({ accountId: other, role: "member", roleId: null }, actor),
    ).toBe(true);
    expect(
      canRequestOwnershipTransfer(
        { accountId: other, role: "member", roleId: null },
        { ...actor, isOwner: false },
      ),
    ).toBe(false);
    expect(
      canRequestOwnershipTransfer(
        { accountId: other, role: "member", roleId: null },
        { ...actor, canWrite: false },
      ),
    ).toBe(false);
  });

  it("never targets the actor, an existing owner or a tenant with a pending transfer", () => {
    expect(
      canRequestOwnershipTransfer({ accountId: self, role: "member", roleId: null }, actor),
    ).toBe(false);
    expect(
      canRequestOwnershipTransfer({ accountId: other, role: "owner", roleId: null }, actor),
    ).toBe(false);
    expect(
      canRequestOwnershipTransfer(
        { accountId: other, role: "member", roleId: null },
        { ...actor, hasPendingOwnershipTransfer: true },
      ),
    ).toBe(false);
  });
});
