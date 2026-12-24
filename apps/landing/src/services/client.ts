import { CLAIM_PATH, LOGIN_PAGE_PATH, MY_TENANTS_PATH, TENANTS_PATH } from "./paths";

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

export interface Subscription {
  readonly status: string;
  readonly plan: string;
  readonly period_end: number | null;
  readonly trial_end: number | null;
  readonly cancel_at_period_end: boolean;
}

export interface Tenant {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly deleted: boolean;
  readonly origin: string | null;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly permissions: readonly string[];
  readonly subscription: Subscription | null;
}

export interface TenantDetail extends Tenant {
  readonly version: string | null;
  readonly last_seen_at: number;
  readonly enrollment_limit: number | null;
}

const segment = (value: string) => encodeURIComponent(value);

export const listTenants = () => servicesFetch<Tenant[]>(MY_TENANTS_PATH);

export const getTenant = (server: string, tenant: string) => servicesFetch<TenantDetail>(`${TENANTS_PATH}/${segment(server)}/${segment(tenant)}`);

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
