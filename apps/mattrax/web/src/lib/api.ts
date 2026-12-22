export type ServicesMode = "off" | "self-hosted" | "cloud";

export type ServerProvider = "mattrax-sso" | "saml" | "oidc";

export type Health = {
  version: string;
  storage: string;
  depot: string;
  services: ServicesMode;
};

export type Identity = {
  provider_name: string;
  subject: string;
  email: string | null;
  name?: string | null;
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

export type TenantSummary = {
  id: string;
  name: string;
  permissions: string[];
};

export type Warning = { code: string; message: string };

export type TenantLink = {
  status: "none" | "active" | "revoked";
  billing_status: "free" | "active" | "none" | "lapsed" | null;
  billing_url: string | null;
};

export type TenantDetail = {
  id: string;
  name: string;
  identity: Identity;
  permissions: string[];
  warnings: Warning[];
  enrollment_url: string | null;
  link: TenantLink | null;
};

export type CreateTenantResult =
  | { status: "created"; tenant_id: string }
  | { status: "awaiting_approval"; tenant_id: string; approve_url: string; expires_at: string };

export type ApprovalKind = "cli" | "android";

export type Approval = {
  id: string;
  kind: ApprovalKind;
  tenant: { id: string; name: string } | null;
  device: { model: string; os: string } | null;
  providers: ProviderOption[];
  expires_at: string;
  identity: Identity | null;
  can_share_device: boolean;
};

export type EnrollmentPage = {
  tenant_id: string;
  tenant_name: string;
  providers: ProviderOption[];
  platforms: { apple: boolean; android: boolean };
  identity: Identity | null;
  can_share_device: boolean;
};

export class ApiError extends Error {
  readonly status: number;
  readonly code: string | undefined;

  constructor(status: number, problem: ProblemBody) {
    super(problem.detail || problem.title || problem.code || `Request failed (${status})`);
    this.status = status;
    this.code = problem.code;
  }
}

type ProblemBody = {
  code?: string;
  title?: string;
  detail?: string;
  provider?: string;
  tenant?: string;
};

export function isStatus(error: unknown, status: number, code?: string): boolean {
  return (
    error instanceof ApiError &&
    error.status === status &&
    (code === undefined || error.code === code)
  );
}

export function signInAgain(provider: string, tenant: string | undefined, returnTo: string): void {
  signInForm({ provider, tenant, return_to: returnTo });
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

async function request<T>(
  path: string,
  options: { method?: string; body?: unknown; text?: boolean } = {},
): Promise<T> {
  const headers: Record<string, string> = {
    accept: options.text ? "text/plain, application/yaml" : "application/json",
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
  if (!response.ok) {
    const problem = parseProblem(text);
    if (response.status === 401 && problem.code === "session-expired" && problem.provider) {
      signInAgain(problem.provider, problem.tenant, currentPath());
      return new Promise<T>(() => {});
    }
    throw new ApiError(response.status, problem);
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

export function currentPath(): string {
  return `${window.location.pathname}${window.location.search}`;
}

export const api = {
  health: () => request<Health>("/api/v1/health"),
  session: () => request<Session>("/auth/session"),
  endSession: () => request<void>("/auth/session", { method: "DELETE" }),
  providers: (tenant?: string) =>
    request<{ providers: ProviderOption[] }>(
      tenant ? `/auth/providers?tenant=${encodeURIComponent(tenant)}` : "/auth/providers",
    ),
  tenants: () => request<TenantSummary[]>("/api/v1/tenants"),
  tenant: (id: string) => request<TenantDetail>(`/api/v1/tenants/${encodeURIComponent(id)}`),
  createTenant: (body: { tenant_id: string; name: string; return_to: string }) =>
    request<CreateTenantResult>("/api/v1/tenants", { method: "POST", body }),
  genesisYaml: (id: string) =>
    request<string>(`/api/v1/tenants/${encodeURIComponent(id)}/deployments/1/config?format=yaml`, {
      text: true,
    }),
  startServiceLink: (id: string) =>
    request<{ approve_url: string; expires_at: string }>(
      `/api/v1/tenants/${encodeURIComponent(id)}/services/link`,
      { method: "POST", body: { return_to: `/t/${id}` } },
    ),
  rotateEnrollmentToken: (id: string) =>
    request<void>(`/api/v1/tenants/${encodeURIComponent(id)}/enrollment-token`, { method: "POST" }),
  approval: (id: string) => request<Approval>(`/auth/approvals/${encodeURIComponent(id)}`),
  decideApproval: (
    id: string,
    body: { decision: "approve" | "deny"; user_code: string; device_user?: "self" | "shared" },
  ) => request<void>(`/auth/approvals/${encodeURIComponent(id)}`, { method: "POST", body }),
  enrollment: (token: string) =>
    request<EnrollmentPage>(`/auth/enrollments/${encodeURIComponent(token)}`),
};
