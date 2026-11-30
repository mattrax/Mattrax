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
 * Minimal Drizzle migration runner.
 *
 * The services database is provisioned independently from the application, so
 * it cannot rely on the application container's migration step. This mirrors
 * the bookkeeping Drizzle uses (one row per migration folder) so `drizzle-kit`
 * can keep generating migrations and both runners agree on what is applied.
 */

export const migrateDatabase = async ({
  databaseUrl,
  migrationsDirectory,
  log = console.log,
}: MigrateOptions): Promise<void> => {
  const config = databaseConfigFromUrl(databaseUrl);
  const migrations = await readMigrations(migrationsDirectory);

  if (migrations.length === 0) {
    log("services: no migrations to apply");

    return;
  }

  await Effect.runPromise(
    runMigrations({
      migrations,
      lockName: "mattrax_services_migrate",
      label: "services",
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
