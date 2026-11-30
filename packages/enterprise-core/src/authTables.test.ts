import { storageTables } from "@yielded/auth-persistence/Adapter";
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

const databaseColumnName = (key: string) =>
  key.replaceAll(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);

const dataTypeFor = (type: "text" | "integer" | "boolean") =>
  type === "boolean" ? "boolean" : type === "integer" ? "number int53" : "string";

const actualColumns = (table: AnyMySqlTable) =>
  Object.fromEntries(
    Object.entries(getTableColumns(table)).map(([key, column]) => [
      key,
      { name: column.name, dataType: column.dataType, notNull: column.notNull },
    ]),
  );

const generatedTables = [
  ["identifiers", authIdentifiers],
  ["credentials", authCredentials],
  ["sessions", authSessions],
  ["pending", authPending],
  ["passkeyCredentials", authPasskeyCredentials],
] as const;

describe("generated auth tables", () => {
  it.each(generatedTables)("matches the library %s storage definition", (role, table) => {
    expect(getTableConfig(table).name).toBe(`auth_${role}`);

    const expected = Object.fromEntries(
      Object.entries(storageTables[role].columns).map(([key, column]) => [
        key,
        {
          name: databaseColumnName(key),
          dataType: dataTypeFor(column.type),
          notNull: !("nullable" in column && column.nullable),
        },
      ]),
    );

    expect(actualColumns(table)).toEqual(expected);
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
