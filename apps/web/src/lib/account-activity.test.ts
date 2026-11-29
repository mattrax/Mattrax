import { describe, expect, test } from "vitest";
import type { AccountAuditEntry, LoginAttemptInfo } from "@mattrax/enterprise-domain/client";
import {
  failedLoginAttemptsSince,
  loginAttemptFailureLabel,
  loginAttemptMatchesQuery,
  loginAttemptMethodLabel,
  mergeAccountActivity,
} from "./account-activity";

const auditEntry = (overrides: Partial<AccountAuditEntry> = {}): AccountAuditEntry => ({
  id: "audit-1",
  action: "account.sign_in",
  category: "account",
  targetType: "session",
  targetId: "session-1",
  actorAccountId: "account-1",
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
  ...overrides,
});

const attempt = (overrides: Partial<LoginAttemptInfo> = {}): LoginAttemptInfo => ({
  id: "attempt-1",
  createdAt: "2026-11-29T11:00:00.000Z",
  success: false,
  method: "passkey",
  factor: null,
  failureReason: "passkey_rejected",
  ip: "203.0.113.0/24",
  browser: "Chrome",
  platform: "macOS",
  deviceType: "desktop",
  ...overrides,
});

describe("the merged account activity stream", () => {
  test("includes failed attempts and not the successful duplicates", () => {
    const events = mergeAccountActivity(
      [auditEntry({ id: "audit-1", createdAt: "2026-11-29T10:00:00.000Z" })],
      [
        attempt({ id: "attempt-failed", createdAt: "2026-11-29T11:00:00.000Z" }),
        attempt({
          id: "attempt-succeeded",
          createdAt: "2026-11-29T12:00:00.000Z",
          success: true,
          failureReason: null,
        }),
      ],
    );

    expect(events.map((event) => event.key)).toEqual(["attempt:attempt-failed", "audit:audit-1"]);
  });

  test("orders both sources newest first with a stable tiebreaker", () => {
    const events = mergeAccountActivity(
      [
        auditEntry({ id: "a", createdAt: "2026-11-29T10:00:00.000Z" }),
        auditEntry({ id: "b", createdAt: "2026-11-29T12:00:00.000Z" }),
      ],
      [attempt({ id: "c", createdAt: "2026-11-29T11:00:00.000Z" })],
    );

    expect(events.map((event) => event.createdAt)).toEqual([
      "2026-11-29T12:00:00.000Z",
      "2026-11-29T11:00:00.000Z",
      "2026-11-29T10:00:00.000Z",
    ]);
  });

  test("keeps failures inside the loaded audit window", () => {
    const attempts = [
      attempt({ id: "new", createdAt: "2026-11-29T12:00:00.000Z" }),
      attempt({ id: "old", createdAt: "2026-11-20T12:00:00.000Z" }),
    ];

    expect(
      failedLoginAttemptsSince(attempts, "2026-11-28T00:00:00.000Z").map((item) => item.id),
    ).toEqual(["new"]);
    expect(failedLoginAttemptsSince(attempts, undefined)).toHaveLength(2);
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
