/** Fetch helpers for the Services pages. Errors carry the server's code and message. */
import { API_PREFIX, LOGIN_PAGE_PATH } from "./paths";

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

export type Role = "owner" | "admin" | "member";

export interface Organization {
  readonly id: string;
  readonly name: string;
  readonly slug: string;
  readonly logo?: string | null;
}

export interface Membership {
  readonly organization: Organization;
  readonly role: Role;
}

export const canManage = (role: Role | undefined) => role === "owner" || role === "admin";

export interface Link {
  readonly id: string;
  readonly organization_id: string;
  readonly tenant_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly hosted: boolean;
  readonly status: "active" | "revoked";
  readonly approved_by: string;
  readonly approved_at: number;
  readonly last_heartbeat_at: number | null;
  readonly server_version: string | null;
  readonly active_devices: number;
  readonly apns_expires_at: number | null;
  readonly warnings: readonly string[];
  readonly billing_status: "free" | "active" | "none" | "lapsed" | null;
}

export interface LinkDetail extends Link {
  readonly approver: { readonly id: string; readonly name: string; readonly email: string } | null;
}

export interface LinkApprovalRequest {
  readonly organization_id: string;
  readonly origin: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly key_sha256: string;
  readonly requested_by: string;
  readonly state: string;
  readonly return_to?: string;
}

export type LinkApprovalResult = { readonly redirect: string } | { readonly checkout_url: string };

const api = (path: string) => `${API_PREFIX}/v1/${path}`;
const segment = (value: string) => encodeURIComponent(value);

export const listMemberships = () => servicesFetch<Membership[]>(api("me/organizations"));

export const listLinks = (org: string) =>
  servicesFetch<{ links: Link[]; billable_devices: number }>(api(`orgs/${segment(org)}/links`));

export const getLink = (id: string) => servicesFetch<LinkDetail>(api(`links/${segment(id)}`));

export const revokeLink = (id: string) => servicesFetch<Link>(api(`links/${segment(id)}/revoke`), { method: "POST" });

export const createLinkApproval = (body: LinkApprovalRequest) =>
  servicesFetch<LinkApprovalResult>(api("link-approvals"), { method: "POST", body });

export const finishLinkApproval = (id: string) =>
  servicesFetch<{ redirect: string }>(api(`link-approvals/${segment(id)}/finish`), { method: "POST" });

/** Send a signed-out person to the login page, then back here. */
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
