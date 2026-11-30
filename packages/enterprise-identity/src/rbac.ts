import { and, eq } from "drizzle-orm";
import { Context, Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  builtInRolePermissions,
  BUILT_IN_ROLE_LABELS,
  isBuiltInTenantRole,
  PERMISSION_SET,
} from "@mattrax/enterprise-domain";
import type { Permission } from "@mattrax/enterprise-domain";

import { descriptorForMethod } from "./dispatch.js";

/** Ambient permission attached by the service proxy to one method invocation. */
export class RequiredPermission extends Context.Service<
  RequiredPermission,
  { readonly permission: Permission; readonly method: string }
>()("@mattrax/enterprise-backend/RequiredPermission") {}

/**
 * Account-scoped methods authenticate the caller but never resolve a tenant
 * membership, so no tenant permission applies and a custom role cannot gain
 * access to them by name.
 *
 * This includes the auth-group operations (sign-in, passkey, session and TOTP
 * ceremonies). Some run before a session exists, but they still resolve an
 * account rather than a tenant, so they carry the same classification.
 */
export const isAccountMethod = (method: string): boolean =>
  descriptorForMethod(method)?.scope === "account";

/**
 * Endpoints that deliberately resolve no tenant membership. They are either
 * account-scoped or deliberately public/token-bound, so `requireTenant` must
 * not apply a tenant permission. Derived from the dispatch descriptors, which
 * are exhaustive over the contract: a new method must state its scope instead
 * of inheriting a coarse fallback.
 */
export const isPublicMethod = (method: string): boolean =>
  descriptorForMethod(method)?.scope === "public";

/**
 * Permission returned for a method outside the descriptor catalogue. It is not
 * part of the catalogue, so neither a built-in role nor a custom role can hold
 * it: an endpoint added without a descriptor is denied until one is added.
 */
export const UNMAPPED_METHOD_PERMISSION = "tenant.unmapped" as Permission;

/**
 * The permission a method requires, or undefined when it resolves no tenant
 * membership. Every known method has a descriptor, so this never falls back to
 * {@link UNMAPPED_METHOD_PERMISSION}; only a runtime string that names no
 * method at all does, which keeps unknown callers fail-closed.
 */
export const permissionForMethod = (method: string): Permission | undefined => {
  const descriptor = descriptorForMethod(method);

  if (!descriptor) return UNMAPPED_METHOD_PERMISSION;

  return descriptor.permission ?? undefined;
};

const rolesOf = (role: string) =>
  role
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);

/** Legacy memberships may carry several comma-separated built-in roles. */
export const hasOwnerRole = (role: string) => rolesOf(role).includes("owner");

type OwnerCandidate = {
  readonly role: string;
  readonly customRoleId?: string | null;
};

/**
 * Owner authority comes only from the built-in owner role. A member assigned a
 * custom role is a delegation, so it must never count as an owner even when the
 * legacy `member.role` column still contains `owner`.
 */
export const isBuiltInOwnerMember = (member: OwnerCandidate) =>
  member.customRoleId == null && hasOwnerRole(member.role);

export type ResolvedTenantRole = {
  readonly roleName: string;
  readonly roleKey: string;
  readonly roleKind: "built-in" | "custom";
  readonly roleId: string | null;
  readonly permissions: ReadonlySet<Permission>;
};

type MemberRole = {
  readonly role: string;
  readonly organizationId: string;
  readonly customRoleId?: string | null;
};

export const resolveTenantRole = (
  db: EnterpriseDb,
  member: MemberRole,
): Effect.Effect<ResolvedTenantRole, unknown, never> =>
  Effect.gen(function* () {
    if (member.customRoleId) {
      const role = yield* db.query.tenantRole.findFirst({
        where: { id: member.customRoleId, organizationId: member.organizationId },
      });

      if (role) return resolveTenantRoleFrom(member, role);
    }

    return resolveTenantRoleFrom(member);
  });

type CustomRoleRow = {
  readonly id: string;
  readonly name: string;
  readonly permissions: unknown;
};

/**
 * Resolve a membership's effective role from rows the caller already loaded.
 *
 * Tenant resolution reads the member, organisation and (for custom roles) the
 * role row anyway, so accepting them here avoids a second query per request
 * while keeping the permission derivation in one place.
 */
export const resolveTenantRoleFrom = (
  member: MemberRole,
  customRole?: CustomRoleRow | null,
): ResolvedTenantRole => {
  if (member.customRoleId && customRole) {
    const permissions = Array.isArray(customRole.permissions) ? customRole.permissions : [];

    return {
      roleName: customRole.name,
      roleKey: customRole.id,
      roleKind: "custom" as const,
      roleId: customRole.id,
      permissions: new Set(
        permissions.filter((permission): permission is Permission =>
          PERMISSION_SET.has(permission),
        ),
      ),
    };
  }

  return {
    roleName: member.role
      .split(",")
      .map((raw) => {
        const part = raw.trim();

        return isBuiltInTenantRole(part) ? BUILT_IN_ROLE_LABELS[part] : part;
      })
      .join(", "),
    roleKey: member.role,
    roleKind: "built-in" as const,
    roleId: null,
    permissions: builtInRolePermissions(member.role),
  };
};

export type TenantAccess = {
  readonly member: typeof schema.member.$inferSelect;
  readonly organization: typeof schema.organization.$inferSelect;
  readonly role: ResolvedTenantRole;
  /**
   * Scope tags this membership may reach. Empty means unscoped (tenant-wide),
   * which is the upgrade default and the effective state for every built-in
   * owner regardless of rows.
   */
  readonly scopeTagIds: ReadonlyArray<string>;
};

/**
 * True when the membership is not narrowed to specific tags. Owners are always
 * unscoped so a tenant cannot lock itself out by tagging its owner.
 */
export const isUnscopedMember = (
  member: OwnerCandidate,
  scopeTagIds: ReadonlyArray<string>,
): boolean => isBuiltInOwnerMember(member) || scopeTagIds.length === 0;

/**
 * Load a caller's membership, organisation and effective role in one query.
 *
 * Every tenant-scoped endpoint needs all three before it can authorise the
 * request. Reading them separately cost three sequential round trips on the
 * request path, which dominates a dashboard load at production database
 * latency. A custom role's row is joined rather than fetched afterwards, so the
 * query count stays at one for both built-in and custom roles.
 */
export const loadTenantAccess = (
  db: EnterpriseDb,
  accountId: string,
  organizationId: string,
): Effect.Effect<TenantAccess | undefined, unknown, never> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({
        member: schema.member,
        organization: schema.organization,
        customRole: {
          id: schema.tenantRole.id,
          name: schema.tenantRole.name,
          permissions: schema.tenantRole.permissions,
        },
        scopeTagId: schema.memberScopeTag.tagId,
      })
      .from(schema.member)
      .innerJoin(schema.organization, eq(schema.organization.id, schema.member.organizationId))
      .leftJoin(
        schema.tenantRole,
        and(
          eq(schema.tenantRole.id, schema.member.customRoleId),
          eq(schema.tenantRole.organizationId, schema.member.organizationId),
        ),
      )
      .leftJoin(
        schema.memberScopeTag,
        and(
          eq(schema.memberScopeTag.memberId, schema.member.id),
          eq(schema.memberScopeTag.organizationId, schema.member.organizationId),
        ),
      )
      .where(
        and(
          eq(schema.member.accountId, accountId),
          eq(schema.member.organizationId, organizationId),
        ),
      );

    const row = rows[0];

    if (!row) return undefined;

    // The scope-tag join duplicates the membership once per allowed tag, so
    // collapse the rows here instead of issuing a second query. Keeping this to
    // one round trip matters: it runs on every tenant request.
    const scopeTagIds = [
      ...new Set(
        rows
          .map((entry: { scopeTagId?: string | null }) => entry.scopeTagId)
          .filter((tagId): tagId is string => typeof tagId === "string" && tagId.length > 0),
      ),
    ];

    return {
      member: row.member,
      organization: row.organization,
      role: resolveTenantRoleFrom(row.member, row.customRole?.id ? row.customRole : undefined),
      scopeTagIds,
    };
  });

/** Normalise the JSON array stored on a role, dropping unknown permissions. */
export const normalizePermissions = (input: ReadonlyArray<string>): Permission[] =>
  [...new Set(input)].filter((permission): permission is Permission =>
    PERMISSION_SET.has(permission),
  );
