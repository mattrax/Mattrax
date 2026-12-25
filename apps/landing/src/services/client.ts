import { CLAIM_PATH, LOGIN_PAGE_PATH, MY_TENANTS_PATH } from "./paths";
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
  readonly server_key: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly deleted: boolean;
  readonly origin: string | null;
  readonly origin_confirmed: boolean;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly permissions: readonly string[];
  readonly subscription: string | null;
  readonly enrollment_limit: number | null;
}

export const listTenants = () => servicesFetch<Tenant[]>(MY_TENANTS_PATH);

export async function getTenant(server: string, tenant: string): Promise<Tenant> {
  const tenantId = parseTenantId(tenant);
  const found = (await listTenants()).find((entry) => entry.server_key === server && entry.tenant_id === tenantId);
  if (!found) throw new ServicesError(404, "not_found", "This tenant doesn't exist or its access gives your account no permission.");
  return found;
}

export const claimServer = (code: string) =>
  servicesFetch<{ server_key: string; origin: string | null }>(CLAIM_PATH, { method: "POST", body: { code } });

export function redirectToLogin() {
  const here = `${window.location.pathname}${window.location.search}`;
  window.location.replace(`${LOGIN_PAGE_PATH}?next=${encodeURIComponent(here)}`);
}

export const formatDate = (seconds: number) =>
  new Date(seconds * 1000).toLocaleDateString(undefined, { year: "numeric", month: "long", day: "numeric" });

export const formatDateTime = (seconds: number) =>
  new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

export function formatAgo(seconds: number, now = Date.now() / 1000): string {
  const delta = Math.max(0, Math.round(now - seconds));
  if (delta < 60) return "just now";
  if (delta < 3600) return `${Math.floor(delta / 60)} min ago`;
  if (delta < 86_400) return `${Math.floor(delta / 3600)} h ago`;
  return `${Math.floor(delta / 86_400)} d ago`;
}

export const errorMessage = (cause: unknown) => (cause instanceof Error ? cause.message : "Something went wrong. Try again.");
