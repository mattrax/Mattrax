import type { TenantEntry } from "~/lib/api/api";

export type TenantSummary = Pick<TenantEntry, "id" | "name" | "permissions">;

const LAST_TENANT_KEY = "mattrax:last-tenant";

/** Self-enroll-only tenants are for devices, not for the dashboard. */
export function isDashboardTenant(tenant: TenantSummary): boolean {
  return tenant.permissions.some((permission) => permission !== "devices:self-enroll");
}

export function dashboardTenants(tenants: TenantSummary[]): TenantSummary[] {
  return tenants.filter(isDashboardTenant);
}

export function permissionSummary(permissions: string[]): string {
  return permissions.length === 1 ? "1 permission" : `${permissions.length} permissions`;
}

export function readLastTenant(): string | undefined {
  if (typeof localStorage === "undefined") return undefined;
  return localStorage.getItem(LAST_TENANT_KEY) ?? undefined;
}

export function rememberTenant(id: string | undefined): void {
  if (typeof localStorage === "undefined" || !id) return;
  localStorage.setItem(LAST_TENANT_KEY, id);
}

/** Where the signed-in root page goes, or null for the empty state. */
export function homeTarget(input: {
  tenants: TenantSummary[];
  lastTenant: string | undefined;
  autoCreate: boolean;
}): string | null {
  const tenants = dashboardTenants(input.tenants);
  const last = tenants.find((tenant) => tenant.id === input.lastTenant);
  if (last) return `/t/${last.id}`;
  if (tenants[0]) return `/t/${tenants[0].id}`;
  if (input.autoCreate) return "/new";
  return null;
}
