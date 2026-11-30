import { d1HttpConfigFromEnv, d1Query } from "@mattrax/cloud-services/d1-http";
import {
  deploymentIdFromFingerprint,
  deploymentKeyFingerprint,
  isDeploymentPublicKey,
} from "@mattrax/crypto";

/**
 * Inspect and manage registered deployment keys in the services D1 database.
 *
 * The deployment itself normally registers its key on the first licence call.
 * These commands are the vendor-side support path: list what is registered and
 * revoke a key after a rotation, when the overlap window is over.
 *
 *   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
 *     pnpm --filter @mattrax/services deployment:identity list --license <id>
 */

const argv = process.argv.slice(2);
const command = argv[0] ?? "help";

const argument = (name: string): string | undefined => {
  const index = argv.indexOf(`--${name}`);

  return index === -1 ? undefined : argv[index + 1]?.trim();
};

const usage = `Usage:
  deployment:identity list --license <deployment-licence-id>
  deployment:identity register --license <id> --public-key <base64url> [--fingerprint <sha256:...>]
  deployment:identity revoke --license <id> --fingerprint <sha256:...>

Environment:
  CLOUDFLARE_ACCOUNT_ID, CLOUDFLARE_API_TOKEN, MATTRAX_SERVICES_D1_ID`;

if (command === "--help" || command === "-h" || command === "help") {
  console.log(usage);
  process.exit(0);
}

const config = d1HttpConfigFromEnv();

if (!config) {
  console.error(
    "CLOUDFLARE_ACCOUNT_ID, CLOUDFLARE_API_TOKEN and MATTRAX_SERVICES_D1_ID are required.",
  );
  process.exit(1);
}

const now = () => Date.now();

const licenseId = argument("license");

if (!licenseId) {
  console.error("--license is required.");
  process.exit(1);
}

const date = (value: unknown): string =>
  typeof value === "number" ? new Date(value).toISOString() : "never";

if (command === "list") {
  const result = await d1Query(
    config,
    `SELECT fingerprint, public_key, algorithm, created_at, updated_at, rotated_at, revoked_at, last_seen_at
     FROM services_deployment_identity
     WHERE license_id = ?
     ORDER BY created_at ASC`,
    [licenseId],
  );

  if (result.rows.length === 0) {
    console.log("No deployment keys are registered for this licence.");
  } else {
    for (const row of result.rows) {
      const fingerprint = typeof row.fingerprint === "string" ? row.fingerprint : "unknown";

      console.log(`fingerprint:    ${fingerprint}`);
      console.log(`deployment id:  ${deploymentIdFromFingerprint(fingerprint)}`);
      console.log(`public key:     ${String(row.public_key ?? "")}`);
      console.log(`created:        ${date(row.created_at)}`);
      console.log(`rotated:        ${date(row.rotated_at)}`);
      console.log(`revoked:        ${date(row.revoked_at)}`);
      console.log(`last seen:      ${date(row.last_seen_at)}`);
      console.log("");
    }
  }
} else if (command === "register") {
  const publicKey = argument("public-key");

  if (!publicKey || !isDeploymentPublicKey(publicKey)) {
    console.error("--public-key must be a base64url Ed25519 public key.");
    process.exit(1);
  }

  const fingerprint = argument("fingerprint") ?? (await deploymentKeyFingerprint(publicKey));
  const expected = await deploymentKeyFingerprint(publicKey);

  if (fingerprint !== expected) {
    console.error("The fingerprint does not match the public key.");
    process.exit(1);
  }

  const existing = await d1Query(
    config,
    "SELECT license_id, revoked_at FROM services_deployment_identity WHERE id = ? LIMIT 1",
    [fingerprint],
  );
  const owner = existing.rows[0]?.license_id;
  const revoked = existing.rows[0]?.revoked_at;

  if (typeof owner === "string" && owner !== licenseId) {
    console.error("That key is registered to a different licence.");
    process.exit(1);
  }

  if (typeof revoked === "number") {
    console.error("That key is revoked. Rotate to a new key instead of re-registering it.");
    process.exit(1);
  }

  const timestamp = now();

  await d1Query(
    config,
    `INSERT INTO services_deployment_identity
      (id, license_id, public_key, fingerprint, algorithm, created_at, updated_at, last_seen_at)
     VALUES (?, ?, ?, ?, 'Ed25519', ?, ?, ?)
     ON CONFLICT(id) DO UPDATE SET
      public_key = excluded.public_key,
      updated_at = excluded.updated_at,
      last_seen_at = excluded.last_seen_at`,
    [fingerprint, licenseId, publicKey, fingerprint, timestamp, timestamp, timestamp],
  );

  console.log(`Registered ${fingerprint} for licence ${licenseId}.`);
  console.log(`deployment id: ${deploymentIdFromFingerprint(fingerprint)}`);
} else if (command === "revoke") {
  const fingerprint = argument("fingerprint");

  if (!fingerprint) {
    console.error("--fingerprint is required.");
    process.exit(1);
  }

  const timestamp = now();
  const result = await d1Query(
    config,
    `UPDATE services_deployment_identity
     SET revoked_at = ?, updated_at = ?
     WHERE license_id = ? AND fingerprint = ? AND revoked_at IS NULL`,
    [timestamp, timestamp, licenseId, fingerprint],
  );

  if (result.changes === 0) {
    console.error("No active key with that fingerprint belongs to this licence.");
    process.exitCode = 1;
  } else {
    console.log(`Revoked ${fingerprint}. The deployment must register a new key.`);
  }
} else {
  console.error(usage);
  process.exit(1);
}
