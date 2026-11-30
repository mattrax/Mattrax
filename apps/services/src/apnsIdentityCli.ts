import type { D1QueryResult, D1Row, D1Scalar } from "@mattrax/cloud-services/d1-http";

/**
 * Operator commands for the manual APNs identity approval record.
 *
 * Approval lives in the services D1 database. The script talks to it through
 * the same D1 HTTP helper as licence issuance, so it needs no Worker, no
 * platform administrator role and no application database access.
 */

export type ApnsIdentityQuery = (
  sql: string,
  params?: ReadonlyArray<D1Scalar>,
) => Promise<D1QueryResult>;

export type ApnsIdentityCommandResult = {
  readonly code: 0 | 1;
  readonly lines: ReadonlyArray<string>;
};

type Parsed = {
  readonly command: string | undefined;
  readonly flags: ReadonlyMap<string, string>;
};

const parse = (argv: ReadonlyArray<string>): Parsed => {
  const flags = new Map<string, string>();
  let command: string | undefined;

  for (let index = 0; index < argv.length; index++) {
    const value = argv[index]!;

    if (value.startsWith("--")) {
      const name = value.slice(2);
      const next = argv[index + 1];

      if (next !== undefined && !next.startsWith("--")) {
        flags.set(name, next);
        index += 1;
      } else {
        flags.set(name, "true");
      }
    } else if (!command) {
      command = value;
    }
  }

  return { command, flags };
};

const usage = [
  "Usage: pnpm --filter @mattrax/services apns:identity <command> [options]",
  "",
  "Commands:",
  "  approve --license <id> --by <operator> [--note <text>]",
  "  revoke  --license <id> [--by <operator>] [--note <text>]",
  "  list    [--json]",
  "  status  --license <id> [--json]",
].join("\n");

type LicenseRow = {
  readonly id: string;
  readonly name: string;
  readonly status: string | null;
  readonly plan: string;
};

const text = (value: unknown): string | null =>
  typeof value === "string" && value.length > 0 ? value : null;

const iso = (value: unknown): string | null => {
  const raw = typeof value === "number" ? value : Number(value);

  if (!Number.isFinite(raw) || raw <= 0) return null;

  return new Date(raw).toISOString();
};

const findLicense = async (query: ApnsIdentityQuery, id: string) => {
  const result = await query(
    "SELECT id, name, status, plan FROM services_deployment_license WHERE id = ? LIMIT 1",
    [id],
  );
  const row = result.rows[0];

  if (!row) return undefined;

  const licenseId = text(row.id);
  const name = text(row.name);

  if (!licenseId || !name) return undefined;

  return {
    id: licenseId,
    name,
    status: text(row.status),
    plan: text(row.plan) ?? "device",
  } satisfies LicenseRow;
};

const approvalRows = async (query: ApnsIdentityQuery, licenseId?: string) => {
  const sql = `SELECT a.license_id, a.approved_at, a.approved_by, a.note, a.revoked_at,
       a.created_at, a.updated_at, l.name, l.status, l.plan
     FROM services_apns_identity_approval a
     LEFT JOIN services_deployment_license l ON l.id = a.license_id
     ${licenseId ? "WHERE a.license_id = ?" : ""}
     ORDER BY a.updated_at DESC`;

  return query(sql, licenseId ? [licenseId] : []);
};

const describe = (row: D1Row) =>
  [
    `licence: ${text(row.license_id) ?? "unknown"}`,
    `name:    ${text(row.name) ?? "-"}`,
    `plan:    ${text(row.plan) ?? "-"}`,
    `status:  ${text(row.status) ?? "-"}`,
    `approved: ${iso(row.approved_at) ?? "pending"} by ${text(row.approved_by) ?? "-"}`,
    `revoked: ${iso(row.revoked_at) ?? "no"}`,
    `note:    ${text(row.note) ?? "-"}`,
  ].join("\n");

export const runApnsIdentityCommand = async (
  argv: ReadonlyArray<string>,
  query: ApnsIdentityQuery,
): Promise<ApnsIdentityCommandResult> => {
  const { command, flags } = parse(argv);
  const json = flags.has("json");

  if (!command || command === "help" || flags.has("help"))
    return { code: command ? 0 : 1, lines: [usage] };

  const licenseId = flags.get("license")?.trim();

  if (command === "list") {
    const result = await approvalRows(query);

    return {
      code: 0,
      lines: json
        ? [JSON.stringify(result.rows, null, 2)]
        : result.rows.length === 0
          ? ["No APNs identity approvals."]
          : result.rows.map((row) => describe(row)),
    };
  }

  if (command !== "approve" && command !== "revoke" && command !== "status")
    return { code: 1, lines: [`Unknown command: ${command}`, "", usage] };

  if (!licenseId) return { code: 1, lines: [`--license is required.\n\n${usage}`] };

  const license = await findLicense(query, licenseId);

  if (!license)
    return {
      code: 1,
      lines: [`No deployment licence found with id ${licenseId}. Run "list" after approval.`],
    };

  if (command === "status") {
    const result = await approvalRows(query, license.id);

    return {
      code: 0,
      lines: json
        ? [JSON.stringify(result.rows[0] ?? null, null, 2)]
        : result.rows[0]
          ? [describe(result.rows[0])]
          : [`Licence ${license.id} has no APNs identity approval.`],
    };
  }

  const now = Date.now();
  const by = flags.get("by")?.trim() || "operator";
  const note = flags.get("note")?.trim() || null;

  if (command === "approve") {
    await query(
      `INSERT INTO services_apns_identity_approval
         (license_id, approved_at, approved_by, note, revoked_at, created_at, updated_at)
       VALUES (?, ?, ?, ?, NULL, ?, ?)
       ON CONFLICT(license_id) DO UPDATE SET
         approved_at = excluded.approved_at,
         approved_by = excluded.approved_by,
         note = excluded.note,
         revoked_at = NULL,
         updated_at = excluded.updated_at`,
      [license.id, now, by, note, now, now],
    );

    return {
      code: 0,
      lines: [`Approved APNs identity signing for ${license.name} (${license.id}) by ${by}.`],
    };
  }

  const existing = await approvalRows(query, license.id);

  if (existing.rows.length === 0)
    return {
      code: 1,
      lines: [`Licence ${license.id} has no approval to revoke.`],
    };

  await query(
    `UPDATE services_apns_identity_approval
        SET revoked_at = ?,
            approved_by = COALESCE(?, approved_by),
            note = COALESCE(?, note),
            updated_at = ?
      WHERE license_id = ?`,
    [now, flags.get("by")?.trim() || null, note, now, license.id],
  );

  return {
    code: 0,
    lines: [`Revoked APNs identity signing for ${license.name} (${license.id}).`],
  };
};
