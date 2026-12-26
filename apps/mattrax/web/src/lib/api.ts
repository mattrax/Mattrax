import { renewFields } from "~/lib/reauth";
import type { SignInAgain } from "~/lib/reauth";

export type HealthStatus = "ok" | "unavailable";

export type Health = {
  version: string;
  storage: HealthStatus;
  depot: HealthStatus;
  services: ServicesHealth;
  tenant_creation: TenantCreation;
};

export type ServicesState = "off" | "connected" | "disconnected";

export type ServicesHealth = {
  state: ServicesState;
  key_id: string | null;
};

export type TenantCreation = {
  services: boolean;
  any_account: boolean;
  secret: boolean;
};

/** The identity a session or token came from: its provider's identity key, subject and verified email. */
export type Actor = {
  provider: string;
  subject: string;
  email?: string | null;
};

export type Session = {
  actor: Actor;
  claims_checked_at: string;
};

export type ProviderOption = {
  id: string;
  name: string;
  protocol: "saml" | "oidc";
  identity: string;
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

type TenantList = { items: (Tenant & { permissions: string[] })[] };

export type Issue = { code: string; pointer: string; message: string };

export type DeviceAllowance = {
  allowed_devices: number | null;
  free_devices: number;
  valid_until: string;
};

export type TenantServices = {
  active_devices: number;
  allowance: DeviceAllowance | null;
};

export type TenantDetail = Tenant & {
  permissions: string[];
  warnings: Issue[];
  services: TenantServices;
};

/** A tenant's enrollment URL and the platforms its active deployment enrolls. */
export type Enrollment = {
  url: string;
  android: boolean;
  apple: boolean;
};

export type DnsRecordStatus = {
  name: string;
  record_type: "TXT" | "CNAME";
  value: string;
  purpose: "verification" | "windows-discovery" | "android-discovery" | "management";
  status: "ok" | "missing" | "mismatch" | "unknown";
  found: string[];
};

export type DomainConnect = {
  provider_name: string;
  apply_url: string;
};

export type DomainStatus = {
  domain: string;
  verified: boolean;
  trusted: boolean;
  records: DnsRecordStatus[];
  domain_connect: DomainConnect | null;
};

/** The tenant's management URL and the DNS records its active configuration needs. */
export type DomainsView = {
  management_url: string;
  default_management_url: string;
  target: string;
  domain: DomainStatus | null;
};

export type ApprovalSubject =
  | { kind: "cli" }
  | { kind: "android"; model: string; os: string };

export type Approval = {
  subject: ApprovalSubject;
  tenant: { id: string; name: string } | null;
  providers: ProviderOption[];
  signed_in: Actor | null;
  started_at: string;
  expires_at: string;
};

export type DeviceOwnership = "self" | "shared";

export type ApprovalDecision = {
  decision: "approve" | "deny";
  user_code: string;
  ownership?: DeviceOwnership;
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
  tenant?: string;
  provider?: string;
};

export class ApiError extends Error {
  readonly status: number;
  readonly code: string | undefined;
  readonly issues: Issue[];
  /** On `401 session-expired`, where to sign in again. */
  readonly signIn: SignInAgain | undefined;

  constructor(status: number, problem: ProblemBody) {
    super(problem.detail || problem.title || problem.code || `Request failed (${status})`);
    this.status = status;
    this.code = problem.code;
    this.issues = problem.issues ?? [];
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
    accept?: "text/plain" | "application/yaml";
    bodyOn?: number[];
    renew?: boolean;
  } = {},
): Promise<T> {
  const headers: Record<string, string> = {
    accept: options.accept ?? "application/json",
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
  if (options.accept) return text as T;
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
  session: () => request<Session>("/api/v1/auth/session"),
  endSession: () => request<void>("/api/v1/auth/session", { method: "DELETE", renew: false }),
  providers: (tenant?: string) =>
    request<{ providers: ProviderOption[] }>(
      tenant ? `/api/v1/auth/providers?tenant=${encodeURIComponent(tenant)}` : "/api/v1/auth/providers",
    ),
  tenants: async (): Promise<TenantSummary[]> => {
    const list = await request<TenantList>("/api/v1/tenants");
    return list.items.map(({ id, name, permissions }) => ({ id, name, permissions }));
  },
  tenant: (id: string) => request<TenantDetail>(tenantPath(id)),
  createTenant: (body: {
    tenant_id: string;
    name: string;
    grant?: string;
    setup_secret?: string;
    config?: unknown;
  }) => request<Tenant>("/api/v1/tenants", { method: "POST", body }),
  genesisYaml: (id: string) =>
    request<string>(`${tenantPath(id)}/deployments/1/config`, { accept: "application/yaml" }),
  enrollmentSettings: (id: string) => request<Enrollment>(`${tenantPath(id)}/enrollment`),
  domains: (id: string) => request<DomainsView>(`${tenantPath(id)}/domains`),
  domainStatus: (id: string, domain: string, managementHost?: string) =>
    request<DomainStatus>(
      `${tenantPath(id)}/domains/${encodeURIComponent(domain)}${
        managementHost ? `?management_host=${encodeURIComponent(managementHost)}` : ""
      }`,
    ),
  rotateEnrollment: (id: string) =>
    request<Enrollment>(`${tenantPath(id)}/enrollment/rotate`, { method: "POST" }),
  approval: (id: string) => request<Approval>(`/api/v1/auth/approvals/${encodeURIComponent(id)}`),
  decideApproval: (id: string, body: ApprovalDecision) =>
    request<ApprovalOutcome>(`/api/v1/auth/approvals/${encodeURIComponent(id)}`, {
      method: "POST",
      body,
    }),
  enrollment: (token: string) =>
    request<EnrollmentInfo>(`/api/v1/enrollments/${encodeURIComponent(token)}`),
};
