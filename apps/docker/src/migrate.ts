import { createHash } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { Effect } from "effect";
import mysql from "mysql2/promise";
import {
  databaseConfigFromUrl,
  folderMillis,
  hasErrnoCode,
  mysqlConnectionOptions,
  runMigrations,
} from "@mattrax/cloud-services";
import type { Migration, MigrateOptions } from "@mattrax/cloud-services";

/**
 * Drizzle stores one folder per migration and one row per applied folder.
 * This runner reproduces the same bookkeeping so `pnpm db:migrate` keeps
 * working against a database that was first provisioned by the container.
 */

export const readMigrations = async (directory: string): Promise<Migration[]> => {
  const entries = await readdir(directory, { withFileTypes: true });
  const migrations: Migration[] = [];

  for (const entry of entries) {
    if (!entry.isDirectory()) continue;

    const file = path.join(directory, entry.name, "migration.sql");

    try {
      const sql = await readFile(file, "utf8");
      migrations.push({
        name: entry.name,
        statements: sql
          .split("--> statement-breakpoint")
          .map((statement) => statement.trim())
          .filter(Boolean),
        hash: createHash("sha256").update(sql).digest("hex"),
        createdAt: folderMillis(entry.name),
      });
    } catch (error) {
      if (!hasErrnoCode(error, "ENOENT")) throw error;
    }
  }

  migrations.sort((left, right) => left.name.localeCompare(right.name));

  return migrations;
};

export const migrate = async ({
  databaseUrl,
  migrationsDirectory,
  log = console.log,
}: MigrateOptions): Promise<void> => {
  // Validate TLS policy, host and port before touching the filesystem or
  // opening a socket. The application pool uses this same decoder.
  const config = databaseConfigFromUrl(databaseUrl);
  const migrations = await readMigrations(migrationsDirectory);

  if (migrations.length === 0) {
    log("mattrax self-host: no migrations to apply");

    return;
  }

  await Effect.runPromise(
    runMigrations({
      migrations,
      lockName: "mattrax_migrate",
      label: "mattrax self-host",
      log,
      connect: Effect.tryPromise({
        try: () =>
          mysql.createConnection({
            ...mysqlConnectionOptions(config),
            multipleStatements: false,
            timezone: "Z",
          }),
        catch: (cause) => cause,
      }),
    }),
  );
};
