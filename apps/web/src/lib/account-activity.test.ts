import { AccountId, AuditId, LoginAttemptId } from "@mattrax/crypto";
import { describe, expect, test } from "vitest";
import type { AccountAuditEntry, LoginAttemptInfo } from "@mattrax/enterprise-domain/client";
import {
  FAILED_SIGN_IN_ACTION,
  loginAttemptFailureLabel,
  loginAttemptMatchesQuery,
  loginAttemptMethodLabel,
  visibleAccountActivity,
} from "./account-activity";

const auditEntry = (
  overrides: Partial<Omit<AccountAuditEntry, "id" | "actorAccountId">> & {
    id?: string;
    actorAccountId?: string;
  } = {},
): AccountAuditEntry => {
  const { id = "audit-1", actorAccountId = "account-1", ...rest } = overrides;

  return {
    id: AuditId.fromParam(id),
    action: "account.sign_in",
    category: "account",
    targetType: "session",
    targetId: "session-1",
    actorAccountId: AccountId.fromParam(actorAccountId),
    actorEmail: "owner@example.com",
    actorType: "account",
    ip: null,
    userAgent: null,
    deviceId: null,
    deviceCertificateFingerprint: null,
    deviceCertificateSerial: null,
    principalId: null,
    protocol: null,
    metadata: { method: "passkey", browser: "Chrome", platform: "macOS" },
    createdAt: "2026-11-29T10:00:00.000Z",
    ...rest,
  };
};

const attempt = (
  overrides: Partial<Omit<LoginAttemptInfo, "id">> & { id?: string } = {},
): LoginAttemptInfo => {
  const { id = "attempt-1", ...rest } = overrides;

  return {
    id: LoginAttemptId.fromParam(id),
    createdAt: "2026-11-29T11:00:00.000Z",
    success: false,
    method: "passkey",
    factor: null,
    failureReason: "passkey_rejected",
    ip: "203.0.113.0/24",
    browser: "Chrome",
    platform: "macOS",
    deviceType: "desktop",
    ...rest,
  };
};

const view = (
  entries: ReadonlyArray<AccountAuditEntry>,
  attempts: ReadonlyArray<LoginAttemptInfo>,
  options: {
    type?: string;
    query?: string;
    hasMoreAuditPages?: boolean;
    oldestAuditLoaded?: string;
  } = {},
) =>
  visibleAccountActivity(entries, attempts, {
    type: options.type ?? "",
    query: options.query ?? "",
    hasMoreAuditPages: options.hasMoreAuditPages ?? false,
    oldestAuditLoaded:
      options.oldestAuditLoaded === undefined
        ? entries.at(-1)?.createdAt
        : options.oldestAuditLoaded,
  });

describe("the visible account activity stream", () => {
  test("keeps older failures hidden while more audit pages remain, then restores them", () => {
    const entries = [
      auditEntry({ id: "newest", createdAt: "2026-11-20T10:00:00.000Z" }),
      auditEntry({ id: "oldest", createdAt: "2026-11-10T10:00:00.000Z" }),
    ];
    const attempts = [
      attempt({ id: "inside", createdAt: "2026-11-21T10:00:00.000Z" }),
      attempt({ id: "before-window", createdAt: "2026-11-09T10:00:00.000Z" }),
    ];

    expect(view(entries, attempts, { hasMoreAuditPages: true }).map((event) => event.key)).toEqual([
      "attempt:inside",
      "audit:newest",
      "audit:oldest",
    ]);

    expect(view(entries, attempts, { hasMoreAuditPages: false }).map((event) => event.key)).toEqual(
      ["attempt:inside", "audit:newest", "audit:oldest", "attempt:before-window"],
    );
  });

  test("the Failed sign-ins filter shows failures and drops other events", () => {
    const entries = [
      auditEntry({ id: "sign-in", action: "account.sign_in" }),
      auditEntry({ id: "token", action: "account.api_token_created" }),
    ];
    const attempts = [
      attempt({ id: "failed" }),
      attempt({
        id: "succeeded",
        success: true,
        failureReason: null,
        createdAt: "2026-11-29T12:00:00.000Z",
      }),
    ];

    expect(
      view(entries, attempts, { type: FAILED_SIGN_IN_ACTION }).map((event) => event.key),
    ).toEqual(["attempt:failed"]);
  });

  test("typing a query narrows audit and sign-in rows", () => {
    const entries = [
      auditEntry({ id: "token", action: "account.api_token_created" }),
      auditEntry({ id: "sign-in", action: "account.sign_in" }),
    ];
    const attempts = [
      attempt({ id: "chrome", browser: "Chrome" }),
      attempt({ id: "firefox", browser: "Firefox", createdAt: "2026-11-29T09:00:00.000Z" }),
    ];

    expect(view(entries, attempts, { query: "token" }).map((event) => event.key)).toEqual([
      "audit:token",
    ]);
    expect(view(entries, attempts, { query: "firefox" }).map((event) => event.key)).toEqual([
      "attempt:firefox",
    ]);
  });

  test("dedupes an audit sign-in failure against its attempt row", () => {
    const createdAt = "2026-11-29T11:00:00.000Z";
    const entries = [
      auditEntry({
        id: "audit-failure",
        action: FAILED_SIGN_IN_ACTION,
        createdAt,
        metadata: { method: "passkey" },
      }),
      auditEntry({
        id: "unmatched-audit-failure",
        action: FAILED_SIGN_IN_ACTION,
        createdAt: "2026-11-28T11:00:00.000Z",
        metadata: { method: "totp" },
      }),
    ];
    const attempts = [attempt({ id: "attempt-failure", createdAt })];

    expect(view(entries, attempts).map((event) => event.key)).toEqual([
      "attempt:attempt-failure",
      "audit:unmatched-audit-failure",
    ]);
  });
});

describe("sign-in attempt presentation", () => {
  test("names the completion factor when it differs from the primary method", () => {
    expect(loginAttemptMethodLabel(attempt({ method: "passkey", factor: "recovery" }))).toBe(
      "Passkey + recovery code",
    );
    expect(loginAttemptMethodLabel(attempt({ method: "passkey", factor: "passkey" }))).toBe(
      "Passkey",
    );
  });

  test("labels known failures and falls back to de-underscored text", () => {
    expect(loginAttemptFailureLabel("rate_limited")).toBe("Too many attempts");
    expect(loginAttemptFailureLabel("not-a-known-code")).toBe("not-a-known-code");
    expect(loginAttemptFailureLabel(null)).toBeNull();
    expect(loginAttemptFailureLabel("some_future_reason")).toBe("some future reason");
  });

  test("searches method, failure and client details case-insensitively", () => {
    const failed = attempt({ method: "totp", failureReason: "invalid_code" });

    expect(loginAttemptMatchesQuery(failed, "authenticator")).toBe(true);
    expect(loginAttemptMatchesQuery(failed, "incorrect")).toBe(true);
    expect(loginAttemptMatchesQuery(failed, "chrome macos")).toBe(true);
    expect(loginAttemptMatchesQuery(failed, "203.0.113")).toBe(true);
    expect(loginAttemptMatchesQuery(failed, "   ")).toBe(true);
    expect(loginAttemptMatchesQuery(failed, "firefox")).toBe(false);
  });
});
