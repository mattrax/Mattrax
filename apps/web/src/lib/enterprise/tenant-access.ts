import type { Accessor } from "solid-js";
import type { TenantInfo } from "@mattrax/enterprise-domain/client";
import { currentTenantDirectory, resolveTenant } from "~/lib/tenant";

export const enabledTenant = (tenantId: Accessor<string | undefined>) => () => Boolean(tenantId());

/**
 * Pick the tenant the UI should show. Tenant-scoped APIs always take the
 * tenant id, but a URL may carry either the id or the canonical slug; both
 * resolve to the same membership. The first membership is a fallback for
 * non-tenant routes (for example the tenant picker or account page).
 */
export function resolveActiveTenant(
  me: { tenants: readonly TenantInfo[] } | undefined,
  tenantKey?: string,
) {
  if (!me) return undefined;

  return resolveTenant(me.tenants, tenantKey, currentTenantDirectory());
}
