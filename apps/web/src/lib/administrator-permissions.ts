import type { TenantAccount } from "@mattrax/enterprise-domain/client";

/** Owner authority is the built-in role only, never a custom-role delegation. */
export const isBuiltInOwnerUser = (account: { role: string; roleId?: string | null }): boolean =>
  !account.roleId &&
  account.role
    .split(",")
    .map((value) => value.trim())
    .includes("owner");

export type AdministratorAuthority = {
  readonly canWrite: boolean;
  readonly isOwner: boolean;
  readonly selfAccountId: string | undefined;
  readonly hasPendingOwnershipTransfer: boolean;
};

/** Role changes mirror the API ceiling and never let an actor edit itself. */
export const canChangeAdministratorRole = (
  account: Pick<TenantAccount, "accountId" | "role" | "roleId">,
  authority: Pick<AdministratorAuthority, "canWrite" | "isOwner" | "selfAccountId">,
): boolean =>
  authority.canWrite &&
  account.accountId !== authority.selfAccountId &&
  (!isBuiltInOwnerUser(account) || authority.isOwner);

/**
 * Ownership transfer is owner-only, write-gated and never targets yourself, an
 * existing owner, or a tenant that already has a transfer waiting for an
 * answer. The API enforces the same rules with the built-in owner check.
 */
export const canRequestOwnershipTransfer = (
  account: Pick<TenantAccount, "accountId" | "role" | "roleId">,
  authority: AdministratorAuthority,
): boolean =>
  authority.isOwner &&
  authority.canWrite &&
  !authority.hasPendingOwnershipTransfer &&
  account.accountId !== authority.selfAccountId &&
  !isBuiltInOwnerUser(account);
