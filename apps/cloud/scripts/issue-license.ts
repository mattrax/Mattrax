import { createHash, randomBytes, randomUUID } from "node:crypto";
import mysql from "mysql2/promise";
import { d1HttpConfigFromEnv, d1Query } from "@mattrax/cloud-services/d1-http";

/**
 * Issue a deployment licence for a self-hosted Mattrax install.
 *
 * The hosted services database is D1. When the Cloudflare variables are set
 * the licence is written there; a legacy MySQL `DATABASE_URL` is also written
 * when present so the Railway APNs relay keeps authenticating self-hosted push
 * during the cutover.
 *
 *   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
 *     pnpm license:issue --name "Acme" --email ops@acme.test
 *
 * The printed key is the only copy: the database stores a SHA-256 hash. Give it
 * to the operator as `MATTRAX_LICENSE_KEY`; the billing and APNs relay URLs
 * are derived from the built-in services origin.
 */

const argument = (name: string): string | undefined => {
  const index = process.argv.indexOf(`--${name}`);

  return index === -1 ? undefined : process.argv[index + 1];
};

const name = argument("name")?.trim();

if (!name) {
  console.error("Usage: issue-license --name <customer> [--email <address>] [--origin <url>]");
  process.exit(1);
}

const databaseUrl = process.env.DATABASE_URL?.trim();
const d1 = d1HttpConfigFromEnv();

if (!databaseUrl && !d1) {
  console.error(
    "Set CLOUDFLARE_ACCOUNT_ID/CLOUDFLARE_API_TOKEN/MATTRAX_SERVICES_D1_ID (D1) or DATABASE_URL (legacy MySQL).",
  );
  process.exit(1);
}

const licenseKey = `mtx_lic_${randomBytes(32).toString("base64url")}`;

const hash = createHash("sha256").update(licenseKey).digest("hex");

const now = new Date();

const id = randomUUID().replaceAll("-", "").slice(0, 24);

const origin = argument("origin")?.trim() || null;
const email = argument("email")?.trim() || null;
const prefix = licenseKey.slice(0, 16);

const insert = `INSERT INTO services_deployment_license
  (id, name, license_key_hash, license_key_prefix, origin, contact_email, plan,
   device_count, tenant_count, cancel_at_period_end, created_at, updated_at)
 VALUES (?, ?, ?, ?, ?, ?, 'device', 0, 0, 0, ?, ?)`;

// Dual-write is not atomic. Write the relay's MySQL row first so an
// already-running APNs relay can authenticate the key immediately; then write
// D1, which is authoritative for billing. If the D1 write fails, delete the
// MySQL row before retrying.
if (databaseUrl) {
  const connection = await mysql.createConnection({ uri: databaseUrl, timezone: "Z" });

  try {
    await connection.query(insert, [id, name, hash, prefix, origin, email, now, now]);
  } finally {
    await connection.end();
  }

  console.log("Wrote the licence to legacy MySQL.");
}

if (d1) {
  await d1Query(d1, insert, [id, name, hash, prefix, origin, email, now.getTime(), now.getTime()]);

  console.log("Wrote the licence to D1.");
}

console.log(`Deployment licence created.
  id:      ${id}
  name:    ${name}
  key:     ${licenseKey}

Set on the self-hosted deployment:
  MATTRAX_LICENSE_KEY=${licenseKey}`);
