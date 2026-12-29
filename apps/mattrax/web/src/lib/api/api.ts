import { ApiError, client, getHealth } from "@mattrax/api";
import type { GetDeploymentConfigErrors, Health } from "@mattrax/api";
import { renewFields } from "~/lib/api/reauth";

export * from "@mattrax/api";

/** Sign-in starts with a browser POST, so the IdP redirect is never a GET a third party can trigger. */
export function signInForm(fields: Record<string, string | undefined>): void {
  const form = document.createElement("form");
  form.method = "POST";
  form.action = "/internal/auth/sso/start";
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

client.interceptors.error.use((error, _response, _request, options) => {
  if (!(error instanceof ApiError)) return error;
  if (options.method === "DELETE" && options.url === "/api/v1/auth/session") return error;
  return renewSession(error) ? new Promise<never>(() => {}) : error;
});

/** The server's health, which it also returns with a 503 when a dependency is unavailable. */
export async function health(): Promise<Health> {
  try {
    return await getHealth();
  } catch (error) {
    if (error instanceof ApiError && error.status === 503) return error.body as Health;
    throw error;
  }
}

export const deploymentConfigYaml = (tenant: string, deployment: string) =>
  client.get<{ 200: string }, GetDeploymentConfigErrors, true, "data">({
    url: "/api/v1/tenants/{tenant}/deployments/{deployment}/config",
    path: { tenant, deployment },
    headers: { accept: "application/yaml" },
    parseAs: "text",
    responseStyle: "data",
  });
