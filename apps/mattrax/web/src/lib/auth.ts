import { createSignal, onSettled } from "solid-js";
export const looksLikeEmail = (value: string) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value.trim());
export function firstSearchValue(value: unknown): string | undefined {
  if (Array.isArray(value)) return typeof value[0] === "string" ? value[0] : undefined;
  return typeof value === "string" ? value : undefined;
}
export type Account = { email: string };
export type BrowserSessionInfo = { account: Account | null; expires_at: string | null; csrf_token: string };
export type ScopeInfo = { name: string; description: string };
export type AuthRequestContext = {
  id: string; kind: "consent" | "device"; client_id: string; client_name: string; logo_uri: string | null;
  client_source: "built-in" | "cimd" | "dcr"; redirect_uri: string | null; scopes: ScopeInfo[];
  state: string | null; user_code: string | null; expires_at: string; signed_in: Account | null;
};
export type DecisionStatus = "approved" | "denied";
export function redirectOrigin(uri: string | null): string | null {
  if (!uri) return null;
  try {
    const url = new URL(uri);
    return url.host ? `${url.protocol}//${url.host}` : null;
  } catch { return null; }
}
export type ApiProblem = { code?: string; detail?: string; attempts_left?: number; error?: string; error_description?: string };
export const errorMessage = (error: unknown, fallback: string) => error instanceof Error ? error.message : fallback;
let csrfToken: string | null = null;
export function setCsrfToken(token: string | null) { csrfToken = token; }
export async function loadSession(): Promise<BrowserSessionInfo> {
  const response = await fetch("/auth/session", { credentials: "include", headers: { accept: "application/json" } });
  const data = (await response.json()) as BrowserSessionInfo;
  if (data.csrf_token) csrfToken = data.csrf_token;
  return data;
}
export async function apiRequest<T>(path: string, options: { method?: string; body?: unknown } = {}): Promise<T> {
  if (!csrfToken) await loadSession();
  const headers: Record<string, string> = { accept: "application/json" };
  if (options.body !== undefined) headers["content-type"] = "application/json";
  if (csrfToken) headers["x-csrf-token"] = csrfToken;
  const response = await fetch(path, {
    method: options.method ?? "GET", credentials: "include", headers,
    body: options.body === undefined ? undefined : JSON.stringify(options.body),
  });
  if (response.status === 204) return undefined as T;
  const text = await response.text();
  let data: unknown = null;
  if (text) { try { data = JSON.parse(text); } catch { data = { detail: text }; } }
  if (!response.ok) {
    const problem = (data ?? {}) as ApiProblem;
    const error = new Error(problem.detail || problem.error_description || problem.error || `Request failed (${response.status})`) as Error & { problem?: ApiProblem; status?: number };
    error.problem = problem; error.status = response.status;
    throw error;
  }
  return data as T;
}
export function safeNext(value: string | undefined, fallback = "/") {
  if (!value) return fallback;
  return value.startsWith("/") && !value.startsWith("//") ? value : fallback;
}
export function currentPathWithQuery() {
  if (typeof window === "undefined") return "/";
  return `${window.location.pathname}${window.location.search}`;
}
export function loginUrl(next = currentPathWithQuery()) { return `/login?next=${encodeURIComponent(next)}`; }
export function usePage(title: string, load?: () => void) {
  onSettled(() => { document.title = title; load?.(); });
}
export function createRequest() {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const run = async (fallback: string, task: () => Promise<void>, onError?: (err: unknown) => void) => {
    setBusy(true); setError(null);
    try { await task(); }
    catch (err) { if (onError) onError(err); else setError(errorMessage(err, fallback)); }
    finally { setBusy(false); }
  };
  return { busy, error, setError, run };
}
