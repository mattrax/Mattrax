import { LOGIN_PAGE_PATH, MY_TENANTS_PATH } from "./paths";
import { parseTenantId } from "./tokens";

export class ServicesError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

export async function servicesFetch<T>(path: string, init: { method?: string; body?: unknown } = {}): Promise<T> {
  const response = await fetch(path, {
    method: init.method ?? "GET",
    headers: init.body === undefined ? undefined : { "content-type": "application/json" },
    body: init.body === undefined ? undefined : JSON.stringify(init.body),
  });
  const data = (await response.json().catch(() => null)) as (T & { code?: string; message?: string }) | null;
  if (!response.ok) {
    throw new ServicesError(response.status, data?.code ?? "unknown", data?.message ?? "Something went wrong. Try again.");
  }
  return data as T;
}

export interface Tenant {
  readonly tenant_id: string;
  readonly name: string;
  readonly permissions: readonly string[];
}

export interface Server {
  readonly server_key: string;
  readonly origin: string;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly tenants: readonly Tenant[];
}

export const listServers = () => servicesFetch<Server[]>(MY_TENANTS_PATH);

export async function getTenant(server: string, tenant: string): Promise<{ readonly server: Server; readonly tenant: Tenant }> {
  const tenantId = parseTenantId(tenant);
  const found = (await listServers()).find((entry) => entry.server_key === server);
  const entry = found?.tenants.find((candidate) => candidate.tenant_id === tenantId);
  if (!found || !entry) {
    throw new ServicesError(404, "not_found", found && !found.connected ? "This tenant's server is offline, so it can't confirm your access right now." : "This tenant doesn't exist or its access gives your account no permission.");
  }
  return { server: found, tenant: entry };
}

export function redirectToLogin() {
  const here = `${window.location.pathname}${window.location.search}`;
  window.location.replace(`${LOGIN_PAGE_PATH}?next=${encodeURIComponent(here)}`);
}

export const errorMessage = (cause: unknown) => (cause instanceof Error ? cause.message : "Something went wrong. Try again.");
