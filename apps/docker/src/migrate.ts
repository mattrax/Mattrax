import { Effect } from "effect";
import mysql from "mysql2/promise";
import {
  databaseConfigFromUrl,
  mysqlConnectionOptions,
  runMigrations,
} from "@mattrax/cloud-services";
import type { MigrateOptions } from "@mattrax/cloud-services";
import { readMigrations } from "@mattrax/cloud-services/migrations-node";

/**
 * Drizzle stores one folder per migration and one row per applied folder.
 * This runner reproduces the same bookkeeping so `pnpm db:migrate` keeps
 * working against a database that was first provisioned by the container.
 */

export { readMigrations };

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
