import { d1HttpConfigFromEnv, d1Query } from "@mattrax/cloud-services/d1-http";
import { apnsIdentityUsage, runApnsIdentityCommand } from "../src/apnsIdentityCli.ts";

/**
 * Approve or revoke vendor-signed APNs identities for a self-hosted licence.
 *
 *   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
 *     pnpm --filter @mattrax/services apns:identity approve \
 *       --license <deployment-licence-id> --by "ops@example.com" --note "Support ticket 123"
 *
 * The command only writes the approval record. Issuance is still gated on an
 * active subscription and the deployment's own CSR request.
 */

const argv = process.argv.slice(2);

// Help is a pure usage request: do not require Cloudflare credentials to print it.
if (argv.length === 0 || argv.includes("--help") || argv.includes("-h") || argv[0] === "help") {
  console.log(apnsIdentityUsage);
  process.exitCode = argv.length === 0 ? 1 : 0;
} else {
  const config = d1HttpConfigFromEnv();

  if (!config) {
    console.error(
      "CLOUDFLARE_ACCOUNT_ID, CLOUDFLARE_API_TOKEN and MATTRAX_SERVICES_D1_ID are required.",
    );
    process.exit(1);
  }

  const result = await runApnsIdentityCommand(argv, (sql, params) =>
    d1Query(config, sql, params),
  );

  for (const line of result.lines) console.log(line);

  process.exitCode = result.code;
}
