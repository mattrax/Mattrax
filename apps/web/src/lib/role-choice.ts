import type { RoleId } from "@mattrax/crypto";
import type { InvitationRoleOption } from "@mattrax/enterprise-domain/client";

/**
 * A selectable role, derived from the API's invitation option.
 *
 * The differences from {@link InvitationRoleOption} are the picker's own view:
 *
 * - `value` is the selector token (`builtin:<role>` or `role:<roleId>`); the
 *   API returns the two ids separately.
 * - `blockedReason` is normalised to `string | null` so every choice has one
 *   shape; the API omits it when the role is assignable.
 * - `roleId` is only the id (the selector token already carries it), so the
 *   API's `null` becomes an absent field.
 */
export type RoleChoice = Pick<InvitationRoleOption, "label" | "assignable"> & {
  readonly value: string;
  readonly role?: InvitationRoleOption["role"];
  readonly roleId?: RoleId;
  readonly blockedReason: string | null;
};

/** The subset a single administrator row renders and edits. */
export type AdministratorRoleChoice = Pick<
  RoleChoice,
  "value" | "label" | "assignable" | "blockedReason"
>;
