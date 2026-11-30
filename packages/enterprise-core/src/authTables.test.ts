import { getTableColumns } from "drizzle-orm";
import { getTableConfig } from "drizzle-orm/mysql-core";
import type { AnyMySqlTable } from "drizzle-orm/mysql-core";
import { describe, expect, it } from "vitest";
import {
  authCredentials,
  authIdentifiers,
  authPasskeyCredentials,
  authPending,
  authSessions,
} from "./schema.ts";

const columnNames = (table: AnyMySqlTable) => Object.keys(getTableColumns(table)).sort();

describe("generated auth tables", () => {
  it("exposes the identifier columns Drizzle call sites update", () => {
    expect(getTableConfig(authIdentifiers).name).toBe("auth_identifiers");
    expect(columnNames(authIdentifiers)).toEqual([
      "active",
      "credentialId",
      "moduleId",
      "namespace",
      "revision",
      "subjectId",
      "value",
      "verifiedAt",
    ]);
    expect(authIdentifiers.verifiedAt.notNull).toBe(false);
  });

  it("exposes the credential authority columns", () => {
    expect(getTableConfig(authCredentials).name).toBe("auth_credentials");
    expect(columnNames(authCredentials)).toEqual([
      "active",
      "credentialId",
      "revision",
      "subjectId",
    ]);
  });

  it("exposes the session columns the account surface reads", () => {
    expect(getTableConfig(authSessions).name).toBe("auth_sessions");
    expect(columnNames(authSessions)).toEqual([
      "absoluteExpiresAt",
      "digest",
      "expiresAt",
      "issuedAt",
      "record",
      "securityRevision",
      "sessionId",
      "subjectId",
    ]);
  });

  it("exposes the pending authentication columns", () => {
    expect(getTableConfig(authPending).name).toBe("auth_pending");
    expect(columnNames(authPending)).toEqual([
      "attemptLimit",
      "bindingDigest",
      "consumed",
      "digest",
      "expiresAt",
      "failedAttempts",
      "flowId",
      "kind",
      "moduleId",
      "snapshot",
      "subjectId",
      "version",
    ]);
  });

  it("exposes the passkey credential columns", () => {
    expect(getTableConfig(authPasskeyCredentials).name).toBe("auth_passkeyCredentials");
    expect(columnNames(authPasskeyCredentials)).toEqual([
      "active",
      "algorithm",
      "backupEligible",
      "backupState",
      "counter",
      "createdAt",
      "credentialId",
      "credentialKey",
      "credentialRevision",
      "enrollmentUserVerified",
      "lastUsedAt",
      "name",
      "primarySignIn",
      "profile",
      "protocolCredentialId",
      "publicKey",
      "rpId",
      "subjectId",
      "userHandle",
    ]);
    expect(authPasskeyCredentials.lastUsedAt.notNull).toBe(false);
  });

  it("retains concrete column types for consumers", () => {
    const identifier: string = authIdentifiers.subjectId.dataType satisfies "string";
    const expiresAt: "number int53" = authPending.expiresAt.dataType satisfies "number int53";
    const active: "boolean" = authPasskeyCredentials.active.dataType satisfies "boolean";
    expect([identifier, expiresAt, active]).toEqual(["string", "number int53", "boolean"]);
  });
});

/** Compile-time contract checks; the function is never called. */
const assertRejectedColumns = () => [
  // @ts-expect-error auth_credentials has no credentialIdd column
  authCredentials.credentialIdd,
  // @ts-expect-error auth_sessions has no subject_id column
  authSessions.subject_id,
  // @ts-expect-error auth_pending has no verifiedAt column
  authPending.verifiedAt,
];

void assertRejectedColumns;
