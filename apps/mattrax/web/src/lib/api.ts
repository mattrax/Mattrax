import { renewFields } from "~/lib/reauth";
import type { SignInAgain } from "~/lib/reauth";

export type ServicesMode = "off" | "self-hosted" | "cloud";

export type ServerProvider = "mattrax-sso" | "saml" | "oidc";

export type HealthStatus = "ok" | "unavailable";

export type Health = {
  version: string;
  storage: HealthStatus;
  depot: HealthStatus;
  services: ServicesMode;
};

export type Identity = {
  provider: string;
  subject: string;
  email?: string | null;
};

export type Session = Identity & {
  claims_checked_at: string;
  via_server: boolean;
  server_provider: ServerProvider;
  can_create_tenants: boolean;
};

export type ProviderOption = {
  id: string;
  name: string;
  protocol: "saml" | "oidc";
};

export type Tenant = {
  id: string;
  name: string;
  domain: string | null;
  created_at: string;
  active_deployment: number | null;
  deleted_at: string | null;
  restore_by: string | null;
};

export type TenantSummary = {
  id: string;
  name: string;
  permissions: string[];
};

type TenantList = { items: { tenant: Tenant; permissions: string[] }[] };

export type Issue = { code: string; pointer: string; message: string };

export type TenantLink = {
  id: string;
  status: "active" | "revoked";
  billing_status?: "free" | "active" | "none" | "lapsed";
  billing_url?: string;
  last_heartbeat_at?: string;
  last_error?: { code: string; message: string; at: string };
};

export type TenantDetail = {
  tenant: Tenant;
  actor: Identity;
  permissions: string[];
  warnings: Issue[];
  enrollment_url: string | null;
  link: TenantLink | null;
};

export type CreateTenantResult =
  | { status: "created"; tenant: Tenant }
  | { status: "awaiting_approval"; tenant_id: string; approve_url: string; expires_at: string };

export type ApprovalKind = "cli" | "android";

export type Approval = {
  kind: ApprovalKind;
  tenant: { id: string; name: string } | null;
  device_model: string | null;
  device_os: string | null;
  providers: ProviderOption[];
  signed_in: Identity | null;
  started_at: string;
  expires_at: string;
};

export type DeviceUser = "self" | "shared";

export type ApprovalDecision = {
  decision: "approve" | "deny";
  user_code: string;
  device_user?: DeviceUser;
};

export type ApprovalOutcome = "approved" | "denied";

export type EnrollmentInfo = {
  tenant: { id: string; name: string };
  providers: ProviderOption[];
  android: boolean;
  android_key_pin: string | null;
  apple: boolean;
};

type ProblemBody = {
  code?: string;
  title?: string;
  detail?: string;
  issues?: Issue[];
  billing_url?: string;
  tenant?: string;
  provider?: string;
};

export class ApiError extends Error {
  readonly status: number;
  readonly code: string | undefined;
  readonly issues: Issue[];
  readonly billingUrl: string | undefined;
  /** On `401 session-expired`, where to sign in again. */
  readonly signIn: SignInAgain | undefined;

  constructor(status: number, problem: ProblemBody) {
    super(problem.detail || problem.title || problem.code || `Request failed (${status})`);
    this.status = status;
    this.code = problem.code;
    this.issues = problem.issues ?? [];
    this.billingUrl = problem.billing_url;
    this.signIn = problem.provider
      ? { provider: problem.provider, tenant: problem.tenant ?? undefined }
      : undefined;
  }
}

export function isStatus(error: unknown, status: number, code?: string): boolean {
  return (
    error instanceof ApiError &&
    error.status === status &&
    (code === undefined || error.code === code)
  );
}

export function isCode(error: unknown, ...codes: string[]): boolean {
  return error instanceof ApiError && error.code !== undefined && codes.includes(error.code);
}

/** Sign-in starts with a browser POST, so the IdP redirect is never a GET a third party can trigger. */
export function signInForm(fields: Record<string, string | undefined>): void {
  const form = document.createElement("form");
  form.method = "POST";
  form.action = "/auth/sso/start";
  for (const [name, value] of Object.entries(fields)) {
    if (value === undefined) continue;
    const input = document.createElement("input");
    input.type = "hidden";
    input.name = name;
    input.value = value;
    form.append(input);
  }
  document.body.append(form);
  form.submit();
}

const RENEW_KEY = "mattrax.renew";

/** Sends the browser back through its provider when its session expired, at most once per cooldown. */
function renewSession(error: ApiError): boolean {
  const last = Number(sessionStorage.getItem(RENEW_KEY));
  const fields = renewFields({
    status: error.status,
    code: error.code,
    signIn: error.signIn,
    pathname: window.location.pathname,
    search: window.location.search,
    lastAttempt: Number.isFinite(last) && last > 0 ? last : undefined,
    now: Date.now(),
  });
  if (!fields) return false;
  sessionStorage.setItem(RENEW_KEY, String(Date.now()));
  signInForm(fields);
  return true;
}

async function request<T>(
  path: string,
  options: {
    method?: string;
    body?: unknown;
    text?: boolean;
    bodyOn?: number[];
    renew?: boolean;
  } = {},
): Promise<T> {
  const headers: Record<string, string> = {
    accept: options.text ? "text/plain" : "application/json",
  };
  if (options.body !== undefined) headers["content-type"] = "application/json";
  const response = await fetch(path, {
    method: options.method ?? "GET",
    credentials: "same-origin",
    headers,
    body: options.body === undefined ? undefined : JSON.stringify(options.body),
  });
  if (response.status === 204) return undefined as T;
  const text = await response.text();
  if (!response.ok && !options.bodyOn?.includes(response.status)) {
    const error = new ApiError(response.status, parseProblem(text));
    if (options.renew !== false && renewSession(error)) return new Promise<T>(() => {});
    throw error;
  }
  if (options.text) return text as T;
  return (text ? JSON.parse(text) : undefined) as T;
}

function parseProblem(text: string): ProblemBody {
  if (!text) return {};
  try {
    return JSON.parse(text) as ProblemBody;
  } catch {
    return { detail: text };
  }
}

const tenantPath = (id: string) => `/api/v1/tenants/${encodeURIComponent(id)}`;

export const api = {
  health: () => request<Health>("/api/v1/health", { bodyOn: [503] }),
  session: () => request<Session>("/auth/session"),
  endSession: () => request<void>("/auth/session", { method: "DELETE", renew: false }),
  providers: (tenant?: string) =>
    request<{ providers: ProviderOption[] }>(
      tenant ? `/auth/providers?tenant=${encodeURIComponent(tenant)}` : "/auth/providers",
    ),
  tenants: async (): Promise<TenantSummary[]> => {
    const list = await request<TenantList>("/api/v1/tenants");
    return list.items.map(({ tenant, permissions }) => ({
      id: tenant.id,
      name: tenant.name,
      permissions,
    }));
  },
  tenant: (id: string) => request<TenantDetail>(tenantPath(id)),
  createTenant: (body: { tenant_id: string; name: string; return_to: string }) =>
    request<CreateTenantResult>("/api/v1/tenants", { method: "POST", body }),
  genesisYaml: (id: string) =>
    request<string>(`${tenantPath(id)}/deployments/1/config.yaml`, { text: true }),
  startServiceLink: (id: string) =>
    request<{ approve_url: string; expires_at: string }>(`${tenantPath(id)}/services/link`, {
      method: "POST",
      body: { return_to: `/t/${id}` },
    }),
  rotateEnrollmentToken: (id: string) =>
    request<{ url: string }>(`${tenantPath(id)}/enrollment-token`, { method: "POST" }),
  approval: (id: string) => request<Approval>(`/auth/approvals/${encodeURIComponent(id)}`),
  decideApproval: (id: string, body: ApprovalDecision) =>
    request<ApprovalOutcome>(`/auth/approvals/${encodeURIComponent(id)}`, {
      method: "POST",
      body,
    }),
  enrollment: (token: string) =>
    request<EnrollmentInfo>(`/auth/enrollments/${encodeURIComponent(token)}`),
};
