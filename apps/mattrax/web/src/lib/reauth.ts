export type SignInAgain = { provider: string; tenant?: string };

export const RENEW_COOLDOWN_MS = 60_000;

const SIGN_IN_PAGES = [/^\/login(\/|$)/, /^\/approvals\//, /^\/enroll\//, /^\/error$/];

/** The `/auth/sso/start` fields that sign an expired session in again, or null when the page must not redirect. */
export function renewFields(input: {
  status: number;
  code: string | undefined;
  signIn: SignInAgain | undefined;
  pathname: string;
  search: string;
  lastAttempt: number | undefined;
  now: number;
}): Record<string, string | undefined> | null {
  if (input.status !== 401 || input.code !== "session-expired" || !input.signIn) return null;
  if (SIGN_IN_PAGES.some((page) => page.test(input.pathname))) return null;
  if (input.lastAttempt !== undefined && input.now - input.lastAttempt < RENEW_COOLDOWN_MS) {
    return null;
  }
  return {
    provider: input.signIn.provider,
    tenant: input.signIn.tenant,
    return_to: input.pathname + input.search,
  };
}
