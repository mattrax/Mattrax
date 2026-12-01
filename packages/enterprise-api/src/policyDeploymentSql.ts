import { DeviceId } from "@mattrax/crypto";
import { sql } from "drizzle-orm";
import type { SQL } from "drizzle-orm";
import type {
  PolicyDeploymentCounts,
  PolicyDeploymentDevice,
  PolicyDeploymentDeviceStatus,
  PolicyDeploymentPlatform,
  PolicyDeliveryState,
} from "@mattrax/enterprise-domain";
import { deploymentDeviceReason } from "./policyDeployment.js";

/**
 * Set-based deployment progress.
 *
 * The overview of one policy version used to load every assignment edge, group
 * member, linked user, declaration and legacy command for the whole reachable
 * fleet, resolve them in memory and slice the page afterwards. This module
 * pushes the same arithmetic into one SQL statement: the scope CTEs mirror
 * `resolvePolicyScopes`, the kind/outcome CTE mirrors
 * `resolveAppleDeviceDelivery`, and window aggregates return the totals from
 * the same statement as the page. The application therefore transfers rows
 * proportional to the requested page, not to the fleet.
 *
 * The in-memory resolver stays as the oracle for the MySQL parity suite and as
 * the fallback for the in-memory test store, which cannot execute joins.
 */

/** One configuration kind from the version's snapshot. */
export type DeploymentConfiguration = {
  readonly kind: string;
  readonly hash: string;
  readonly hasVariables: boolean;
  readonly legacy: boolean;
};

export type DeploymentQueryInput = {
  readonly organizationId: string;
  readonly policyId: string;
  /** Declarable Apple kinds only, in snapshot order. */
  readonly configurations: ReadonlyArray<DeploymentConfiguration>;
  readonly limit: number;
  readonly offset: number;
};

/** Values MySQL returns for a raw deployment row. */
export type RawDeploymentValue =
  | string
  | number
  | bigint
  | boolean
  | Date
  | null
  | undefined;

/** A raw row keyed by the aliases in the deployment queries. */
export type RawDeploymentRow = Record<string, RawDeploymentValue>;

/**
 * Expressions that parse the `policyId:kind` declaration identifier.
 *
 * They take the identifier column explicitly so a correlated subquery can
 * never resolve a bare `identifier` to the wrong table.
 */
const declarationPolicyId = (identifier: SQL): SQL => sql`(CASE
  WHEN LOCATE(':', ${identifier}) = 0 THEN ${identifier}
  ELSE LEFT(${identifier}, LOCATE(':', ${identifier}) - 1)
END)`;

const declarationKind = (identifier: SQL): SQL => sql`(CASE
  WHEN LOCATE(':', ${identifier}) = 0 THEN ''
  ELSE SUBSTRING(${identifier}, LOCATE(':', ${identifier}) + 1)
END)`;

const configurationRows = (configurations: ReadonlyArray<DeploymentConfiguration>): SQL =>
  configurations.length === 0
    ? sql`SELECT NULL AS kind, NULL AS hash, 0 AS is_legacy, 0 AS has_variables, 0 AS ordinal WHERE 1 = 0`
    : sql.join(
        configurations.map(
          (configuration, ordinal) =>
            sql`SELECT ${configuration.kind} AS kind, ${configuration.hash} AS hash, ${configuration.legacy ? 1 : 0} AS is_legacy, ${configuration.hasVariables ? 1 : 0} AS has_variables, ${ordinal} AS ordinal`,
        ),
        sql` UNION ALL `,
      );

/** The version's device-scoped configuration rows. */
const configurationsCte = (input: DeploymentQueryInput): SQL => sql`
configurations AS (
  ${configurationRows(input.configurations)}
)
`;

/**
 * Declaration outcomes for a device set.
 *
 * The page query uses every evidence device; the failed-kinds read passes only
 * the page's devices, so it never materialises the fleet's kind rows.
 */
const kindStatusCte = (input: DeploymentQueryInput, source: SQL): SQL => sql`
kind_status AS (
  SELECT ed.device_id, c.kind, c.ordinal,
    CASE
      WHEN decl.identifier IS NULL THEN
        CASE WHEN EXISTS (
          SELECT 1 FROM device_declaration other
          WHERE other.device_id = ed.device_id
            AND BINARY ${declarationKind(sql`other.identifier`)} = BINARY c.kind
            AND BINARY ${declarationPolicyId(sql`other.identifier`)} <> BINARY ''
            AND BINARY ${declarationPolicyId(sql`other.identifier`)} <> BINARY ${input.policyId}
        ) THEN 'overridden' ELSE 'unreported' END
      WHEN (c.is_legacy = 1
        OR c.has_variables = 1
        OR decl.server_token IS NULL
        OR decl.server_token = ''
        OR BINARY decl.server_token = BINARY c.hash) = 0 THEN
        CASE WHEN LOWER(TRIM(decl.valid)) IN ('invalid', 'failed', 'error')
          THEN 'ignored' ELSE 'unreported' END
      WHEN LOWER(TRIM(decl.valid)) IN ('invalid', 'failed', 'error') THEN 'failed'
      WHEN LOWER(TRIM(decl.valid)) <> 'valid' THEN 'unreported'
      WHEN decl.active = 0 THEN 'unreported'
      ELSE 'delivered'
    END AS outcome
  FROM ${source} ed
  JOIN configurations c ON c.ordinal IS NOT NULL
  LEFT JOIN device_declaration decl
    ON decl.device_id = ed.device_id
    AND BINARY decl.identifier = BINARY CONCAT(${input.policyId}, ':', c.kind)
)
`;

/**
 * One row per device the version's progress view reports, before paging.
 *
 * - `scoped_devices` is the assignment graph resolved like
 *   `resolvePolicyScopes`: direct includes beat every exclusion, an
 *   exclude-mode group vetoes include-mode groups, excluded directory users do
 *   not contribute, and a direct user include survives a group user exclusion.
 * - `out_of_scope_devices` are reachable Apple devices that still hold a
 *   declaration for this version but are no longer in scope.
 * - `kind_status` mirrors `resolveAppleDeviceDelivery`: own declarations win
 *   over another policy's, a token mismatch is unreported, a stale failure is
 *   ignored, and a kind provided by another policy is overridden.
 */
const scopeCtes = (input: DeploymentQueryInput): SQL => sql`
WITH tenant_devices AS (
  SELECT d.id AS device_id, d.name, d.proto, da.declaration_mode
  FROM device d
  LEFT JOIN device_apple da ON da.device_id = d.id
  WHERE d.organization_id = ${input.organizationId}
),
group_members AS (
  SELECT gd.group_id, gd.device_id
  FROM group_device gd
  JOIN tenant_devices td ON td.device_id = gd.device_id
  WHERE NOT EXISTS (
    SELECT 1 FROM group_exclusion ge
    WHERE ge.group_id = gd.group_id
      AND ge.target = 'device'
      AND ge.target_id = gd.device_id
  )
),
active_users AS (
  SELECT u.id AS user_id
  FROM ${sql.raw('`user`')} u
  WHERE u.organization_id = ${input.organizationId} AND u.disabled = 0
),
user_group_members AS (
  SELECT ugm.group_id, ugm.user_id
  FROM user_group_member ugm
  JOIN active_users au ON au.user_id = ugm.user_id
),
direct_device_includes AS (
  SELECT dp.device_id
  FROM device_policy dp
  JOIN tenant_devices td ON td.device_id = dp.device_id
  WHERE dp.policy_id = ${input.policyId} AND dp.mode = 'include'
),
direct_device_excludes AS (
  SELECT dp.device_id
  FROM device_policy dp
  JOIN tenant_devices td ON td.device_id = dp.device_id
  WHERE dp.policy_id = ${input.policyId} AND dp.mode = 'exclude'
),
group_device_includes AS (
  SELECT gm.device_id
  FROM group_policy gp
  JOIN enterprise_group eg ON eg.id = gp.group_id AND eg.organization_id = ${input.organizationId}
  JOIN group_members gm ON gm.group_id = gp.group_id
  WHERE gp.policy_id = ${input.policyId} AND gp.mode = 'include'
),
group_device_excludes AS (
  SELECT gm.device_id
  FROM group_policy gp
  JOIN enterprise_group eg ON eg.id = gp.group_id AND eg.organization_id = ${input.organizationId}
  JOIN group_members gm ON gm.group_id = gp.group_id
  WHERE gp.policy_id = ${input.policyId} AND gp.mode = 'exclude'
),
excluded_devices AS (
  SELECT device_id FROM direct_device_excludes
  UNION
  SELECT device_id FROM group_device_excludes
),
group_scoped_devices AS (
  SELECT gi.device_id
  FROM group_device_includes gi
  WHERE NOT EXISTS (
    SELECT 1 FROM excluded_devices ed WHERE ed.device_id = gi.device_id
  )
),
direct_scoped_devices AS (
  SELECT device_id FROM direct_device_includes
  UNION
  SELECT device_id FROM group_scoped_devices
),
direct_user_includes AS (
  SELECT up.user_id
  FROM user_policy up
  JOIN active_users au ON au.user_id = up.user_id
  WHERE up.organization_id = ${input.organizationId}
    AND up.policy_id = ${input.policyId}
    AND up.mode = 'include'
),
direct_user_excludes AS (
  SELECT up.user_id
  FROM user_policy up
  JOIN active_users au ON au.user_id = up.user_id
  WHERE up.organization_id = ${input.organizationId}
    AND up.policy_id = ${input.policyId}
    AND up.mode = 'exclude'
),
user_group_includes AS (
  SELECT ugm.user_id
  FROM user_group_policy ugp
  JOIN user_group_members ugm ON ugm.group_id = ugp.group_id
  WHERE ugp.organization_id = ${input.organizationId}
    AND ugp.policy_id = ${input.policyId}
    AND ugp.mode = 'include'
),
user_group_excludes AS (
  SELECT ugm.user_id
  FROM user_group_policy ugp
  JOIN user_group_members ugm ON ugm.group_id = ugp.group_id
  WHERE ugp.organization_id = ${input.organizationId}
    AND ugp.policy_id = ${input.policyId}
    AND ugp.mode = 'exclude'
),
included_users AS (
  SELECT user_id FROM direct_user_includes
  UNION
  SELECT gi.user_id
  FROM user_group_includes gi
  WHERE NOT EXISTS (
    SELECT 1 FROM direct_user_excludes de WHERE de.user_id = gi.user_id
  )
  AND NOT EXISTS (
    SELECT 1 FROM user_group_excludes ge WHERE ge.user_id = gi.user_id
  )
),
user_scoped_devices AS (
  SELECT du.device_id
  FROM included_users iu
  JOIN device_user du ON du.user_id = iu.user_id AND du.organization_id = ${input.organizationId}
  JOIN tenant_devices td ON td.device_id = du.device_id
  WHERE NOT EXISTS (
    SELECT 1 FROM excluded_devices ed WHERE ed.device_id = du.device_id
  )
),
scoped_devices AS (
  SELECT device_id FROM direct_scoped_devices
  UNION
  SELECT device_id FROM user_scoped_devices
),
-- Every device the assignment graph reaches, including exclude-mode groups
-- and devices linked to a user assignment. Out-of-scope evidence is only
-- reported for devices that were reachable at all.
candidate_assignment_users AS (
  SELECT up.user_id
  FROM user_policy up
  WHERE up.organization_id = ${input.organizationId} AND up.policy_id = ${input.policyId}
  UNION
  SELECT ugm.user_id
  FROM user_group_policy ugp
  JOIN user_group_member ugm ON ugm.group_id = ugp.group_id
  WHERE ugp.organization_id = ${input.organizationId} AND ugp.policy_id = ${input.policyId}
),
candidate_devices AS (
  SELECT dp.device_id
  FROM device_policy dp
  WHERE dp.policy_id = ${input.policyId}
  UNION
  SELECT gd.device_id
  FROM group_policy gp
  JOIN enterprise_group eg ON eg.id = gp.group_id AND eg.organization_id = ${input.organizationId}
  JOIN group_device gd ON gd.group_id = gp.group_id
  WHERE gp.policy_id = ${input.policyId}
  UNION
  SELECT du.device_id
  FROM device_user du
  WHERE du.organization_id = ${input.organizationId}
    AND du.user_id IN (SELECT user_id FROM candidate_assignment_users)
),
out_of_scope_devices AS (
  SELECT cd.device_id
  FROM candidate_devices cd
  JOIN tenant_devices td ON td.device_id = cd.device_id
  WHERE td.proto = 'apple'
    AND cd.device_id NOT IN (SELECT device_id FROM scoped_devices)
    AND EXISTS (
      SELECT 1 FROM device_declaration d
      WHERE d.device_id = cd.device_id
        AND BINARY ${declarationPolicyId(sql`d.identifier`)} = BINARY ${input.policyId}
    )
),
tracked_scoped_devices AS (
  SELECT sd.device_id
  FROM scoped_devices sd
  JOIN tenant_devices td ON td.device_id = sd.device_id
  WHERE td.proto = 'apple' AND (td.declaration_mode IS NULL OR td.declaration_mode <> 'legacy')
),
evidence_devices AS (
  SELECT device_id FROM tracked_scoped_devices
  UNION
  SELECT device_id FROM out_of_scope_devices
),
legacy_installs AS (
  SELECT dc.device_id, MAX(dc.updated_at) AS installed_at
  FROM device_command dc
  JOIN scoped_devices sd ON sd.device_id = dc.device_id
  JOIN tenant_devices td ON td.device_id = dc.device_id
  WHERE td.proto = 'apple'
    AND td.declaration_mode = 'legacy'
    AND dc.request_type = 'InstallProfile'
    AND dc.status = 'succeeded'
  GROUP BY dc.device_id
),
${configurationsCte(input)},
-- This mirrors resolveAppleDeviceDelivery rather than policySummary.ts's
-- aggregate: the deployment view also needs out-of-scope evidence and legacy
-- command times. Like the resolver's evidence map, declarations whose parsed
-- policy id is empty are ignored, hence the explicit <> '' override check.
${kindStatusCte(input, sql`evidence_devices`)},
device_delivery AS (
  SELECT device_id,
    SUM(outcome = 'failed') AS failed_kinds,
    SUM(outcome = 'delivered') AS delivered_kinds,
    SUM(outcome = 'overridden') AS overridden_kinds,
    COUNT(*) AS total_kinds
  FROM kind_status
  GROUP BY device_id
),
device_evidence AS (
  SELECT ed.device_id, MAX(d.updated_at) AS last_evidence_at
  FROM evidence_devices ed
  JOIN configurations c ON c.ordinal IS NOT NULL
  JOIN device_declaration d
    ON d.device_id = ed.device_id
    AND BINARY ${declarationKind(sql`d.identifier`)} = BINARY c.kind
  WHERE BINARY ${declarationPolicyId(sql`d.identifier`)} <> BINARY ''
  GROUP BY ed.device_id
)
`;

/** The device status/evidence rows, appended after {@link scopeCtes}. */
const deviceRowsCte = (input: DeploymentQueryInput): SQL => sql`
,
device_rows AS (
  SELECT
    sd.device_id,
    td.name,
    td.proto,
    CASE
      WHEN td.proto <> 'apple' THEN 'untracked'
      WHEN td.declaration_mode = 'legacy' THEN 'untracked'
      WHEN ${input.configurations.length} = 0 THEN 'not-applicable'
      WHEN dd.failed_kinds > 0 THEN 'failed'
      WHEN dd.total_kinds > 0 AND dd.delivered_kinds = dd.total_kinds THEN 'delivered'
      WHEN dd.total_kinds > 0 AND dd.overridden_kinds = dd.total_kinds THEN 'not-applicable'
      ELSE 'pending'
    END AS status,
    CASE
      WHEN td.proto <> 'apple' OR td.declaration_mode = 'legacy' THEN 0
      WHEN ${input.configurations.length} = 0 THEN 0
      ELSE ${input.configurations.length} - COALESCE(dd.overridden_kinds, 0)
    END AS applicable_kinds,
    CASE
      WHEN td.proto <> 'apple' OR td.declaration_mode = 'legacy' THEN 0
      WHEN ${input.configurations.length} = 0 THEN 0
      ELSE COALESCE(dd.delivered_kinds, 0)
    END AS delivered_kinds,
    CASE
      WHEN td.proto = 'apple' AND td.declaration_mode = 'legacy' THEN li.installed_at
      WHEN td.proto <> 'apple' THEN NULL
      WHEN ${input.configurations.length} = 0 THEN NULL
      ELSE ev.last_evidence_at
    END AS last_evidence_at,
    1 AS is_scoped,
    CASE
      WHEN td.proto = 'apple' AND (td.declaration_mode IS NULL OR td.declaration_mode <> 'legacy')
      THEN 1 ELSE 0
    END AS is_tracked
  FROM scoped_devices sd
  JOIN tenant_devices td ON td.device_id = sd.device_id
  LEFT JOIN device_delivery dd ON dd.device_id = sd.device_id
  LEFT JOIN device_evidence ev ON ev.device_id = sd.device_id
  LEFT JOIN legacy_installs li ON li.device_id = sd.device_id
  UNION ALL
  SELECT
    ood.device_id,
    td.name,
    td.proto,
    'not-in-scope' AS status,
    0 AS applicable_kinds,
    COALESCE(dd.delivered_kinds, 0) AS delivered_kinds,
    ev.last_evidence_at,
    0 AS is_scoped,
    0 AS is_tracked
  FROM out_of_scope_devices ood
  JOIN tenant_devices td ON td.device_id = ood.device_id
  LEFT JOIN device_delivery dd ON dd.device_id = ood.device_id
  LEFT JOIN device_evidence ev ON ev.device_id = ood.device_id
)
`;

const statusOrder = sql`CASE status
  WHEN 'failed' THEN 0
  WHEN 'pending' THEN 1
  WHEN 'delivered' THEN 2
  WHEN 'untracked' THEN 3
  WHEN 'not-applicable' THEN 4
  ELSE 5
END`;

/**
 * The page and its totals.
 *
 * Window aggregates run before LIMIT, so the same statement returns exact
 * counts for the whole status set alongside one bounded page. An offset past
 * the end has no row to carry them; the handler then runs
 * {@link buildPolicyDeploymentCountsQuery} from the same CTE.
 */
export const buildPolicyDeploymentDevicesQuery = (input: DeploymentQueryInput): SQL => sql`
${scopeCtes(input)}${deviceRowsCte(input)}
SELECT
  device_id AS deviceId,
  name,
  proto,
  status,
  applicable_kinds AS applicableKinds,
  delivered_kinds AS deliveredKinds,
  last_evidence_at AS lastEvidenceAt,
  COUNT(*) OVER () AS totalCount,
  SUM(is_scoped) OVER () AS scopedCount,
  SUM(is_tracked) OVER () AS trackedCount,
  SUM(status = 'delivered') OVER () AS deliveredCount,
  SUM(status = 'pending') OVER () AS pendingCount,
  SUM(status = 'failed') OVER () AS failedCount,
  SUM(status = 'not-applicable') OVER () AS notApplicableCount,
  SUM(status = 'untracked') OVER () AS untrackedCount,
  SUM(status = 'not-in-scope') OVER () AS notInScopeCount
FROM device_rows
-- Action-needed first, then the resolver's case/accent-insensitive name order.
-- MySQL has no ICU collation, so pin the production collation explicitly; the
-- fixture database is utf8mb4_bin while production defaults to 0900_ai_ci.
ORDER BY
  ${statusOrder},
  LOWER(name) COLLATE utf8mb4_0900_ai_ci,
  device_id
LIMIT ${input.limit} OFFSET ${input.offset}
`;

/** Exact totals when the requested page is empty. */
export const buildPolicyDeploymentCountsQuery = (input: DeploymentQueryInput): SQL => sql`
${scopeCtes(input)}${deviceRowsCte(input)}
SELECT
  COUNT(*) AS totalCount,
  SUM(is_scoped) AS scopedCount,
  SUM(is_tracked) AS trackedCount,
  SUM(status = 'delivered') AS deliveredCount,
  SUM(status = 'pending') AS pendingCount,
  SUM(status = 'failed') AS failedCount,
  SUM(status = 'not-applicable') AS notApplicableCount,
  SUM(status = 'untracked') AS untrackedCount,
  SUM(status = 'not-in-scope') AS notInScopeCount
FROM device_rows
`;

/**
 * Failed kinds for one page.
 *
 * `GROUP_CONCAT` silently truncates at `group_concat_max_len` (1024 bytes by
 * default), which would cut a kind name out of the user-visible failure
 * reason. Fetching the failing rows for the page keeps the exact order and is
 * bounded by the page's devices rather than the fleet.
 */
export const buildPolicyDeploymentFailedKindsQuery = (
  input: DeploymentQueryInput,
  deviceIds: ReadonlyArray<string>,
): SQL => sql`
WITH ${configurationsCte(input)},
page_devices AS (
  ${
    deviceIds.length === 0
      ? sql`SELECT NULL AS device_id WHERE 1 = 0`
      : sql.join(
          deviceIds.map((deviceId) => sql`SELECT ${deviceId} AS device_id`),
          sql` UNION ALL `,
        )
  }
),
${kindStatusCte(input, sql`page_devices`)}
SELECT ks.device_id AS deviceId, ks.kind AS kind
FROM kind_status ks
JOIN page_devices pd ON pd.device_id = ks.device_id
WHERE ks.outcome = 'failed'
ORDER BY ks.device_id, ks.ordinal
`;

/** Failed kinds grouped by device, preserving the snapshot's configuration order. */
export const policyDeploymentFailedKindsByDevice = (
  rows: ReadonlyArray<RawDeploymentRow>,
): ReadonlyMap<string, ReadonlyArray<string>> => {
  const byDevice = new Map<string, string[]>();

  for (const row of rows) {
    const deviceId = String(row.deviceId ?? "");
    const kind = String(row.kind ?? "");
    const kinds = byDevice.get(deviceId) ?? [];

    kinds.push(kind);
    byDevice.set(deviceId, kinds);
  }

  return byDevice;
};

const numberValue = (value: RawDeploymentValue): number => {
  const parsed = typeof value === "number" ? value : Number(value);

  return Number.isFinite(parsed) ? parsed : 0;
};

const isoValue = (value: RawDeploymentValue): string | null => {
  if (value === null || value === undefined || value === "") return null;

  if (value instanceof Date) return value.toISOString();

  if (typeof value !== "string" && typeof value !== "number") return null;

  const parsed = new Date(value);

  return Number.isNaN(parsed.getTime()) ? null : parsed.toISOString();
};

const platformOf = (proto: string): PolicyDeploymentPlatform => {
  switch (proto) {
    case "win":
      return "windows";
    case "android":
      return "android";
    default:
      return "apple";
  }
};

const statusOf = (value: RawDeploymentValue): PolicyDeploymentDeviceStatus => {
  switch (value) {
    case "pending":
    case "delivered":
    case "failed":
    case "not-applicable":
    case "untracked":
    case "not-in-scope":
      return value;
    default:
      throw new Error("Unexpected policy deployment status from SQL: " + String(value));
  }
};

export type DeploymentAggregate = {
  readonly counts: PolicyDeploymentCounts;
  /** Apple devices on the DDM path in scope. */
  readonly tracked: number;
};

/** Counts and the tracked-device total from a page or counts row. */
export const policyDeploymentAggregate = (row: RawDeploymentRow): DeploymentAggregate => ({
  counts: {
    total: numberValue(row.totalCount),
    scoped: numberValue(row.scopedCount),
    delivered: numberValue(row.deliveredCount),
    pending: numberValue(row.pendingCount),
    failed: numberValue(row.failedCount),
    notApplicable: numberValue(row.notApplicableCount),
    untracked: numberValue(row.untrackedCount),
    notInScope: numberValue(row.notInScopeCount),
  },
  tracked: numberValue(row.trackedCount),
});

/**
 * The same state machine as `resolvePolicyDeployment`, fed by aggregate
 * counts instead of the device rows. The MySQL parity suite pins the two.
 */
export const policyDeploymentStateFromAggregate = (input: {
  readonly declarableConfigurations: number;
  readonly hasUserScopedConfigurations: boolean;
  readonly counts: PolicyDeploymentCounts;
  readonly tracked: number;
}): PolicyDeliveryState => {
  const applicable = input.counts.delivered + input.counts.pending + input.counts.failed;

  if (input.declarableConfigurations === 0)
    return input.hasUserScopedConfigurations ? "user-channel" : "no-configurations";

  if (input.counts.scoped === 0) return "no-devices";

  if (input.tracked === 0) return "not-tracked";

  if (applicable === 0) return "not-applicable";

  if (input.counts.delivered === applicable) return "delivered";

  if (input.counts.delivered > 0) return "partial";

  if (input.counts.failed > 0) return "failed";

  return "pending";
};

/** One SQL page row mapped to the public contract. */
export const policyDeploymentDeviceFromRow = (
  row: RawDeploymentRow,
  input: {
    readonly declarableConfigurations: number;
    /** Device-scoped snapshot entries, including non-declarable kinds. */
    readonly deviceConfigurationCount: number;
    readonly hasUserScopedConfigurations: boolean;
    /** Failing kinds for this device, in snapshot order. */
    readonly failedKinds?: ReadonlyArray<string>;
  },
): PolicyDeploymentDevice => {
  const proto = String(row.proto ?? "");
  const status = statusOf(row.status);
  const platform = platformOf(proto);
  const applicableKinds = numberValue(row.applicableKinds);
  const deliveredKinds = numberValue(row.deliveredKinds);
  const lastEvidenceAt = isoValue(row.lastEvidenceAt);

  const reason = (() => {
    switch (status) {
      case "failed":
        return deploymentDeviceReason.failed(input.failedKinds ?? []);
      case "delivered":
        return deploymentDeviceReason.delivered(input.declarableConfigurations);
      case "not-applicable":
        return input.declarableConfigurations === 0
          ? deploymentDeviceReason.noDeclarableKinds(
              input.hasUserScopedConfigurations && input.deviceConfigurationCount === 0,
            )
          : deploymentDeviceReason.overridden();
      case "pending":
        return deploymentDeviceReason.pending(deliveredKinds, applicableKinds);
      case "untracked":
        return platform === "apple"
          ? deploymentDeviceReason.legacy(lastEvidenceAt !== null)
          : deploymentDeviceReason.untracked(platform);
      case "not-in-scope":
        return deploymentDeviceReason.notInScope();
    }
  })();

  return {
    deviceId: DeviceId.fromParam(String(row.deviceId ?? "")),
    name: String(row.name ?? ""),
    platform,
    status,
    applicableKinds,
    deliveredKinds,
    lastEvidenceAt,
    reason,
  };
};
