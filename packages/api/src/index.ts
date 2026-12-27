import { client } from "./generated/client.gen";
import type { Issue } from "./generated/types.gen";

export * from "./generated";
export { client };

export type SignInAgain = { provider: string; tenant?: string };

type Problem = {
  code?: string;
  title?: string;
  detail?: string;
  message?: string;
  issues?: Issue[];
  provider?: string;
  tenant?: string;
};

function problemOf(body: unknown): Problem {
  if (typeof body === "object" && body !== null) return body;
  if (typeof body === "string" && body) return { detail: body };
  return {};
}

export class ApiError extends Error {
  readonly status: number;
  readonly code: string | undefined;
  readonly issues: Issue[];
  readonly signIn: SignInAgain | undefined;
  readonly body: unknown;

  constructor(status: number, body: unknown) {
    const problem = problemOf(body);
    super(problem.detail || problem.message || problem.title || problem.code || `Request failed (${status})`);
    this.name = "ApiError";
    this.status = status;
    this.code = problem.code;
    this.issues = problem.issues ?? [];
    this.signIn = problem.provider
      ? { provider: problem.provider, tenant: problem.tenant ?? undefined }
      : undefined;
    this.body = body;
  }
}

export function isStatus(error: unknown, status: number, code?: string): error is ApiError {
  return (
    error instanceof ApiError &&
    error.status === status &&
    (code === undefined || error.code === code)
  );
}

export function isCode(error: unknown, ...codes: string[]): error is ApiError {
  return error instanceof ApiError && error.code !== undefined && codes.includes(error.code);
}

client.interceptors.error.use((error, response) =>
  response && !response.ok ? new ApiError(response.status, error) : error,
);
