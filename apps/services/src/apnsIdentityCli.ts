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

export const apnsIdentityUsage = [
  "Usage: pnpm --filter @mattrax/services apns:identity <command> [options]",
  "",
  "Commands:",
  "  approve --license <id> --by <operator> [--note <text>]",
  "  revoke  --license <id> --by <operator> [--note <text>]",
  "  list    [--json]",
  "  status  --license <id> [--json]",
  "  prune   [--days <n>]",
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
  const sql = `SELECT l.id AS license_id, l.name, l.status, l.plan,
       a.approved_at, a.approved_by, a.note, a.revoked_at, a.revoked_by,
       a.revoked_note, a.updated_at AS approval_updated_at
     FROM services_deployment_license l
     LEFT JOIN services_apns_identity_approval a ON a.license_id = l.id
     ${licenseId ? "WHERE l.id = ?" : ""}
     ORDER BY COALESCE(a.updated_at, l.updated_at) DESC`;

  return query(sql, licenseId ? [licenseId] : []);
};

const describe = (row: D1Row) =>
  [
    `licence: ${text(row.license_id) ?? "unknown"}`,
    `name:    ${text(row.name) ?? "-"}`,
    `plan:    ${text(row.plan) ?? "-"}`,
    `status:  ${text(row.status) ?? "-"}`,
    `approved: ${iso(row.approved_at) ?? "pending"} by ${text(row.approved_by) ?? "-"}`,
    `revoked: ${iso(row.revoked_at) ?? "no"}${text(row.revoked_by) ? ` by ${text(row.revoked_by)}` : ""}`,
    `note:    ${text(row.note) ?? "-"}`,
    `revoke note: ${text(row.revoked_note) ?? "-"}`,
  ].join("\n");

export const runApnsIdentityCommand = async (
  argv: ReadonlyArray<string>,
  query: ApnsIdentityQuery,
): Promise<ApnsIdentityCommandResult> => {
  const { command, flags } = parse(argv);
  const json = flags.has("json");

  if (!command || command === "help" || flags.has("help"))
    return { code: command ? 0 : 1, lines: [apnsIdentityUsage] };

  if (command === "prune") {
    const rawDays = flags.get("days");
    const days = rawDays === undefined ? 365 : Number(rawDays);

    if (!Number.isSafeInteger(days) || days < 1)
      return { code: 1, lines: ["--days must be a positive integer."] };

    const cutoff = Date.now() - days * 86_400_000;
    const requests = await query(
      "DELETE FROM services_apns_identity_request WHERE created_at < ?",
      [cutoff],
    );
    const limiters = await query(
      "DELETE FROM services_apns_identity_rate_limit WHERE updated_at < ?",
      [cutoff],
    );

    return {
      code: 0,
      lines: [
        `Pruned ${requests.changes} identity request(s) and ${limiters.changes} rate-limit row(s) older than ${days} day(s).`,
      ],
    };
  }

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
    return { code: 1, lines: [`Unknown command: ${command}`, "", apnsIdentityUsage] };

  if (!licenseId)
    return { code: 1, lines: [`--license is required.\n\n${apnsIdentityUsage}`] };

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
  const by = flags.get("by")?.trim();
  const note = flags.get("note")?.trim() || null;

  if (command === "approve") {
    if (!by)
      return {
        code: 1,
        lines: ["--by is required so the approval has an accountable operator."],
      };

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
  const approval = existing.rows[0];

  if (!approval || !iso(approval.approved_at))
    return {
      code: 1,
      lines: [`Licence ${license.id} has no approval to revoke.`],
    };

  if (!by)
    return {
      code: 1,
      lines: ["--by is required so the revocation has an accountable operator."],
    };

  await query(
    `UPDATE services_apns_identity_approval
        SET revoked_at = ?,
            revoked_by = ?,
            revoked_note = ?,
            updated_at = ?
      WHERE license_id = ?`,
    [now, by, note, now, license.id],
  );

  return {
    code: 0,
    lines: [`Revoked APNs identity signing for ${license.name} (${license.id}).`],
  };
};
