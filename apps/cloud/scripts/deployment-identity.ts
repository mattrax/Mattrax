import { Effect } from "effect";
import mysql from "mysql2/promise";
import type { RowDataPacket } from "mysql2/promise";
import { deploymentIdFromFingerprint } from "@mattrax/crypto";
import { DEPLOYMENT_IDENTITY_ROW_ID, generateDeploymentIdentity } from "@mattrax/enterprise-core";
import { registerDeploymentIdentityForRotation } from "./deploymentIdentityCli.ts";
import { mysqlConnectionOptionsFromUrl } from "./mysqlCredentials.ts";

/**
 * Show or rotate this deployment's Ed25519 identity.
 *
 *   DATABASE_URL=… AUTH_SECRET=… MATTRAX_LICENSE_KEY=… \
 *     pnpm --filter @mattrax/cloud deployment:identity show
 *
 *   DATABASE_URL=… AUTH_SECRET=… MATTRAX_LICENSE_KEY=… ORIGIN=https://mdm.example.com \
 *     pnpm --filter @mattrax/cloud deployment:identity rotate
 *
 * Rotation registers the new public key with services *before* replacing the
 * local row. The old key stays registered (and usable by a process that has
 * not restarted) until an operator revokes it:
 *
 *   pnpm --filter @mattrax/services deployment:identity revoke --license <id> --fingerprint <old>
 *
 * The private key is sealed with AUTH_SECRET and never printed.
 */

const argv = process.argv.slice(2);
const command = argv[0] ?? "show";

const argument = (name: string): string | undefined => {
  const index = argv.indexOf(`--${name}`);

  return index === -1 ? undefined : argv[index + 1];
};

const usage = `Usage:
  deployment:identity show
  deployment:identity rotate [--origin https://mdm.example.com] [--no-register]

Environment:
  DATABASE_URL          MySQL connection string (required)
  AUTH_SECRET           seals the private key (required for rotate)
  MATTRAX_LICENSE_KEY   registers the new public key with services
  ORIGIN                deployment origin sent with registration
  MATTRAX_SERVICES_URL  defaults to https://services.mattrax.app`;

if (command === "--help" || command === "-h" || command === "help") {
  console.log(usage);
  process.exit(0);
}

if (command !== "show" && command !== "rotate") {
  console.error(usage);
  process.exit(1);
}

const databaseUrl = process.env.DATABASE_URL?.trim();

if (!databaseUrl) {
  console.error("DATABASE_URL is required.");
  process.exit(1);
}

type IdentityRow = RowDataPacket & {
  public_key: string;
  fingerprint: string;
  algorithm: string;
  created_at: Date;
  updated_at: Date;
  rotated_at: Date | null;
};

const connection = await mysql.createConnection({
  ...mysqlConnectionOptionsFromUrl(databaseUrl),
  timezone: "Z",
});

const load = async (): Promise<IdentityRow | undefined> => {
  const [rows] = await connection.query<IdentityRow[]>(
    "SELECT public_key, fingerprint, algorithm, created_at, updated_at, rotated_at FROM deployment_identity WHERE id = ? LIMIT 1",
    [DEPLOYMENT_IDENTITY_ROW_ID],
  );

  return rows[0];
};

const print = (row: IdentityRow): void => {
  console.log(`fingerprint:    ${row.fingerprint}`);
  console.log(`deployment id:  ${deploymentIdFromFingerprint(row.fingerprint)}`);
  console.log(`algorithm:      ${row.algorithm}`);
  console.log(`public key:     ${row.public_key}`);
  console.log(`created:        ${row.created_at.toISOString()}`);
  console.log(`updated:        ${row.updated_at.toISOString()}`);
  console.log(`rotated:        ${row.rotated_at?.toISOString() ?? "never"}`);
};

try {
  if (command === "show") {
    const row = await load();

    if (!row) {
      console.error(
        "No deployment identity exists yet. Start the server once (it is created on first boot) or run rotate.",
      );
      process.exitCode = 1;
    } else {
      print(row);
    }
  } else {
    const authSecret = process.env.AUTH_SECRET?.trim();

    if (!authSecret) {
      console.error("AUTH_SECRET is required to seal the rotated private key.");
      process.exitCode = 1;
    } else {
      const existing = await load();
      const licenseKey = process.env.MATTRAX_LICENSE_KEY?.trim();
      const origin = argument("origin")?.trim() || process.env.ORIGIN?.trim();
      const localOnly = argv.includes("--no-register");

      if (!localOnly && (!licenseKey || !origin)) {
        console.error(
          "MATTRAX_LICENSE_KEY and ORIGIN are required to register the rotated key. Pass --no-register only for an intentional offline rotation.",
        );
        process.exitCode = 1;
      } else {
        if (localOnly)
          console.warn(
            "Local-only rotation: services will reject the new key until it is registered.",
          );

        const generated = await Effect.runPromise(
          generateDeploymentIdentity({ authSecret, now: new Date() }),
        );

        if (!localOnly && licenseKey && origin) {
          await Effect.runPromise(
            registerDeploymentIdentityForRotation({
              servicesUrl: process.env.MATTRAX_SERVICES_URL ?? "https://services.mattrax.app",
              licenseKey,
              fetch: globalThis.fetch,
              origin,
              identity: {
                publicKey: generated.publicKey,
                fingerprint: generated.fingerprint,
                algorithm: generated.algorithm,
              },
              previousFingerprint: existing?.fingerprint ?? null,
            }),
          );

          console.log("Registered the new public key with services.");
        }

        await connection.query(
          `INSERT INTO deployment_identity
            (id, public_key, fingerprint, algorithm, sealed_private_key, created_at, updated_at, rotated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)
           ON DUPLICATE KEY UPDATE
            public_key = VALUES(public_key),
            fingerprint = VALUES(fingerprint),
            algorithm = VALUES(algorithm),
            sealed_private_key = VALUES(sealed_private_key),
            updated_at = VALUES(updated_at),
            rotated_at = VALUES(rotated_at)`,
          [
            DEPLOYMENT_IDENTITY_ROW_ID,
            generated.publicKey,
            generated.fingerprint,
            generated.algorithm,
            generated.sealedPrivateKey,
            generated.createdAt,
            generated.updatedAt,
            generated.rotatedAt ?? generated.updatedAt,
          ],
        );

        const written = await load();

        console.log("Deployment identity rotated. Restart the server to use the new key.");
        if (existing)
          console.log(
            `Previous fingerprint (still registered until revoked): ${existing.fingerprint}`,
          );
        if (written) print(written);
      }
    }
  }
} finally {
  await connection.end();
}
