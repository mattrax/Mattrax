import { Effect } from "effect";
import mysql from "mysql2/promise";
import type { RowDataPacket } from "mysql2/promise";
import { databaseConfigFromUrl, mysqlConnectionOptions } from "@mattrax/cloud-services";

/**
 * Licence lookup for the legacy Railway relay.
 *
 * The billing schema moved to D1 with the Worker cutover, but APNs delivery
 * still runs on the Node service until the push queue moves into the main
 * application binary. The relay only needs to map a licence key hash to a
 * deployment id, so it reads the legacy MySQL `services_deployment_license`
 * table directly while the Worker owns the D1 copy.
 */
export const makeLegacyLicenceLookup = (databaseUrl: string) => {
  const pool = mysql.createPool({
    ...mysqlConnectionOptions(databaseConfigFromUrl(databaseUrl)),
    multipleStatements: false,
    timezone: "Z",
  });

  return {
    lookup: (hash: string) =>
      Effect.tryPromise({
        try: async () => {
          const [rows] = await pool.query<RowDataPacket[]>(
            "SELECT id FROM services_deployment_license WHERE license_key_hash = ? LIMIT 1",
            [hash],
          );
          const id: unknown = rows[0]?.id;

          return typeof id === "string" ? id : undefined;
        },
        catch: (cause) => cause,
      }),
    close: () => pool.end(),
  };
};
