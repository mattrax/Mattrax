import { LOGIN_ATTEMPT_FAILURES } from "@mattrax/enterprise-domain/client";
import type {
  AccountAuditEntry,
  LoginAttemptFactor,
  LoginAttemptFailure,
  LoginAttemptInfo,
  LoginAttemptMethod,
} from "@mattrax/enterprise-domain/client";

/** The audit action written the first time a session authenticates. */
export const SIGN_IN_ACTION = "account.sign_in";

/**
 * Rejected sign-ins are stored in the sign-in attempt log rather than the
 * account audit stream, so the activity panel merges them itself.
 */
export const FAILED_SIGN_IN_ACTION = "account.sign_in_failed";

export type AccountActivityEvent =
  | {
      readonly kind: "audit";
      readonly key: string;
      readonly createdAt: string;
      readonly entry: AccountAuditEntry;
    }
  | {
      readonly kind: "attempt";
      readonly key: string;
      readonly createdAt: string;
      readonly attempt: LoginAttemptInfo;
    };

export const LOGIN_METHOD_LABELS: Record<LoginAttemptMethod, string> = {
  passkey: "Passkey",
  totp: "Authenticator code",
  sso: "Single sign-on",
  recovery: "Account recovery",
  "api-token": "API token",
};

const FACTOR_LABELS: Record<LoginAttemptFactor, string> = {
  passkey: "passkey",
  totp: "authenticator code",
  recovery: "recovery code",
  sso: "single sign-on",
};

const FAILURE_LABELS: Record<LoginAttemptFailure, string> = {
  invalid_code: "Incorrect code",
  unknown_account: "Unknown account",
  expired: "Expired challenge",
  disabled: "Account disabled",
  mfa_failed: "Second factor rejected",
  passkey_rejected: "Passkey rejected",
  sso_rejected: "Single sign-on rejected",
  recovery_rejected: "Recovery link rejected",
  rate_limited: "Too many attempts",
  not_member: "Not a member of the organisation",
  failed: "Rejected",
};

const isLoginAttemptFailure = (reason: string): reason is LoginAttemptFailure =>
  LOGIN_ATTEMPT_FAILURES.some((value) => value === reason);

/**
 * Name the primary proof and, when it differs, the step that completed the
 * sign-in: a passkey finished with a recovery code reads as
 * "Passkey + recovery code".
 */
export const loginAttemptMethodLabel = (attempt: LoginAttemptInfo): string => {
  const primary = LOGIN_METHOD_LABELS[attempt.method];
  const factor = attempt.factor;

  if (!factor || factor === attempt.method) return primary;

  return `${primary} + ${FACTOR_LABELS[factor]}`;
};

export const loginAttemptFailureLabel = (reason: string | null | undefined): string | null =>
  reason === null || reason === undefined
    ? null
    : isLoginAttemptFailure(reason)
      ? (FAILURE_LABELS[reason] ?? reason.replaceAll("_", " "))
      : reason.replaceAll("_", " ");

export const loginAttemptDeviceLabel = (attempt: LoginAttemptInfo): string => {
  const parts = [attempt.browser, attempt.platform].filter((part): part is string => Boolean(part));

  return parts.length > 0 ? parts.join(" on ") : "Unrecognised device";
};

/** Everything the client-side sign-in search can match, lower-cased. */
export const loginAttemptSearchText = (attempt: LoginAttemptInfo): string =>
  [
    LOGIN_METHOD_LABELS[attempt.method],
    attempt.factor ? FACTOR_LABELS[attempt.factor] : null,
    loginAttemptFailureLabel(attempt.failureReason),
    attempt.browser,
    attempt.platform,
    attempt.deviceType,
    attempt.ip,
    attempt.success ? "signed in success" : "failed sign in",
  ]
    .filter((part): part is string => Boolean(part))
    .join(" ")
    .toLowerCase();

export const loginAttemptMatchesQuery = (attempt: LoginAttemptInfo, query: string): boolean => {
  const needle = query.trim().toLowerCase();

  return needle.length === 0 || loginAttemptSearchText(attempt).includes(needle);
};

/**
 * Failed attempts are the only ones the activity stream does not already
 * contain: successful sign-ins are recorded as `account.sign_in` audit events
 * with the same method and client descriptor.
 */
export const failedLoginAttemptsSince = (
  attempts: ReadonlyArray<LoginAttemptInfo>,
  since: string | undefined,
): LoginAttemptInfo[] =>
  attempts.filter(
    (attempt) => !attempt.success && (since === undefined || attempt.createdAt >= since),
  );

/** Merge both sources newest first, with a stable tiebreaker for equal times. */
export const mergeAccountActivity = (
  entries: ReadonlyArray<AccountAuditEntry>,
  attempts: ReadonlyArray<LoginAttemptInfo>,
): AccountActivityEvent[] =>
  [
    ...entries.map((entry): AccountActivityEvent => ({
      kind: "audit",
      key: `audit:${entry.id}`,
      createdAt: entry.createdAt,
      entry,
    })),
    ...failedLoginAttemptsSince(attempts, undefined).map((attempt): AccountActivityEvent => ({
      kind: "attempt",
      key: `attempt:${attempt.id}`,
      createdAt: attempt.createdAt,
      attempt,
    })),
  ].sort(
    (left, right) =>
      right.createdAt.localeCompare(left.createdAt) || right.key.localeCompare(left.key),
  );
