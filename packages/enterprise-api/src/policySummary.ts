import { sql } from "drizzle-orm";
import type { SQL } from "drizzle-orm";
import type { PolicyDeliveryInfo } from "@mattrax/enterprise-domain";
import { isDeclarableAppleKind } from "./policyList.js";

/**
 * Set-based policy summary derivation.
 *
 * The list used to load every assignment edge, group member, linked device and
 * declaration for the page's policies and resolve them in memory. This module
 * pushes that arithmetic into one grouped query: every CTE is tenant-scoped and
 * the output has one row per requested policy, so the application transfers and
 * decodes bytes proportional to the page rather than the fleet.
 *
 * The pure parts (classifying configurations and turning aggregate counts into
 * the public delivery shape) live here so they can be tested against the
 * resolver without a database. The query builder is tested for structure; the
 * in-memory fake cannot execute arbitrary joins.
 */

/** One device-scoped declarable Apple configuration on a page policy. */
export type PolicySummaryConfiguration = {
  readonly policyId: string;
  readonly kind: string;
  readonly hash: string;
  /** Payload, used to classify OS warn/off rules. */
  readonly data?: unknown;
  /** True when the payload contains policy variables (resolved-token rule). */
  readonly hasVariables: boolean;
  /** Legacy device/custom profiles compare by status, not by token. */
  readonly legacy: boolean;
};

/** One row returned by {@link buildPolicySummaryQuery}. */
export type PolicyAggregateRow = {
  readonly policyId: string;
  readonly scopedDevices: number;
  readonly scopedUsers: number;
  readonly trackedDevices: number;
  readonly legacyDevices: number;
  readonly deliveredDevices: number;
  readonly failedDevices: number;
  readonly overriddenDevices: number;
  readonly pendingDevices: number;
};

const ids = (values: ReadonlyArray<string>) =>
  values.length === 0
    ? sql`NULL`
    : sql.join(
        values.map((value) => sql`${value}`),
        sql`, `,
      );

const policyRows = (policyIds: ReadonlyArray<string>): SQL =>
  policyIds.length === 0
    ? sql`SELECT NULL AS policy_id WHERE 1 = 0`
    : sql.join(
        policyIds.map((policyId) => sql`SELECT ${policyId} AS policy_id`),
        sql` UNION ALL `,
      );

const configurationRows = (configurations: ReadonlyArray<PolicySummaryConfiguration>): SQL => {
  if (configurations.length === 0)
    return sql`SELECT NULL AS policy_id, NULL AS kind, NULL AS hash, 0 AS is_legacy, 0 AS has_variables WHERE 1 = 0`;

  return sql.join(
    configurations.map(
      (configuration) =>
        sql`SELECT ${configuration.policyId} AS policy_id, ${configuration.kind} AS kind, ${configuration.hash} AS hash, ${configuration.legacy ? 1 : 0} AS is_legacy, ${configuration.hasVariables ? 1 : 0} AS has_variables`,
    ),
    sql` UNION ALL `,
  );
};

/**
 * Count a page's policy scope and Apple delivery evidence in one query.
 *
 * The CTEs mirror `resolvePolicyScopes` and `resolveAppleDeviceDelivery`
 * exactly:
 *
 * - a device exclusion is membership-level and only removes that device from
 *   that group; an exclude-mode group assignment vetoes every include-mode
 *   group for the policy;
 * - a direct device include still wins over both;
 * - user-sourced devices come from active users in direct or directory-group
 *   assignments, minus the policy's device exclusions;
 * - a declaration token must match the current hash unless the kind is a
 *   legacy profile or contains variables;
 * - a stale failure is ignored, a valid inactive report is unreported, and a
 *   kind reported by another policy is overridden.
 */
export const buildPolicySummaryQuery = (input: {
  readonly organizationId: string;
  readonly policyIds: ReadonlyArray<string>;
  readonly configurations: ReadonlyArray<PolicySummaryConfiguration>;
}): SQL => sql`
WITH page_policies AS (
  ${policyRows(input.policyIds)}
),
tenant_devices AS (
  SELECT d.id AS device_id, d.proto, da.declaration_mode
  FROM device d
  LEFT JOIN device_apple da ON da.device_id = d.id
  WHERE d.organization_id = ${input.organizationId}
),
active_users AS (
  SELECT u.id AS user_id
  FROM ${sql.raw("`user`")} u
  WHERE u.organization_id = ${input.organizationId} AND u.disabled = 0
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
user_group_members AS (
  SELECT ugm.group_id, ugm.user_id
  FROM user_group_member ugm
  JOIN active_users au ON au.user_id = ugm.user_id
  -- group_exclusion references enterprise_group, not user_group. The resolver
  -- does not apply device-group user exclusions to directory user groups, so
  -- joining those ids here would be a dead predicate.
),
direct_device_includes AS (
  SELECT dp.policy_id, dp.device_id
  FROM device_policy dp
  JOIN tenant_devices td ON td.device_id = dp.device_id
  WHERE dp.policy_id IN (${ids(input.policyIds)}) AND dp.mode = 'include'
),
direct_device_excludes AS (
  SELECT dp.policy_id, dp.device_id
  FROM device_policy dp
  JOIN tenant_devices td ON td.device_id = dp.device_id
  WHERE dp.policy_id IN (${ids(input.policyIds)}) AND dp.mode = 'exclude'
),
group_device_includes AS (
  SELECT gp.policy_id, gm.device_id
  FROM group_policy gp
  JOIN enterprise_group eg ON eg.id = gp.group_id AND eg.organization_id = ${input.organizationId}
  JOIN group_members gm ON gm.group_id = gp.group_id
  WHERE gp.policy_id IN (${ids(input.policyIds)}) AND gp.mode = 'include'
),
group_device_excludes AS (
  SELECT gp.policy_id, gm.device_id
  FROM group_policy gp
  JOIN enterprise_group eg ON eg.id = gp.group_id AND eg.organization_id = ${input.organizationId}
  JOIN group_members gm ON gm.group_id = gp.group_id
  WHERE gp.policy_id IN (${ids(input.policyIds)}) AND gp.mode = 'exclude'
),
excluded_devices AS (
  SELECT policy_id, device_id FROM direct_device_excludes
  UNION
  SELECT policy_id, device_id FROM group_device_excludes
),
group_scoped_devices AS (
  SELECT gi.policy_id, gi.device_id
  FROM group_device_includes gi
  WHERE NOT EXISTS (
    SELECT 1 FROM excluded_devices ed
    WHERE ed.policy_id = gi.policy_id AND ed.device_id = gi.device_id
  )
),
direct_scoped_devices AS (
  SELECT policy_id, device_id FROM direct_device_includes
  UNION
  SELECT policy_id, device_id FROM group_scoped_devices
),
direct_user_includes AS (
  SELECT up.policy_id, up.user_id
  FROM user_policy up
  JOIN active_users au ON au.user_id = up.user_id
  WHERE up.organization_id = ${input.organizationId}
    AND up.policy_id IN (${ids(input.policyIds)})
    AND up.mode = 'include'
),
direct_user_excludes AS (
  SELECT up.policy_id, up.user_id
  FROM user_policy up
  JOIN active_users au ON au.user_id = up.user_id
  WHERE up.organization_id = ${input.organizationId}
    AND up.policy_id IN (${ids(input.policyIds)})
    AND up.mode = 'exclude'
),
user_group_includes AS (
  SELECT ugp.policy_id, ugm.user_id
  FROM user_group_policy ugp
  JOIN user_group_members ugm ON ugm.group_id = ugp.group_id
  WHERE ugp.organization_id = ${input.organizationId}
    AND ugp.policy_id IN (${ids(input.policyIds)})
    AND ugp.mode = 'include'
),
user_group_excludes AS (
  SELECT ugp.policy_id, ugm.user_id
  FROM user_group_policy ugp
  JOIN user_group_members ugm ON ugm.group_id = ugp.group_id
  WHERE ugp.organization_id = ${input.organizationId}
    AND ugp.policy_id IN (${ids(input.policyIds)})
    AND ugp.mode = 'exclude'
),
included_users AS (
  SELECT policy_id, user_id FROM direct_user_includes
  UNION
  SELECT gi.policy_id, gi.user_id
  FROM user_group_includes gi
  WHERE NOT EXISTS (
    SELECT 1 FROM direct_user_excludes de
    WHERE de.policy_id = gi.policy_id AND de.user_id = gi.user_id
  )
  AND NOT EXISTS (
    SELECT 1 FROM user_group_excludes ge
    WHERE ge.policy_id = gi.policy_id AND ge.user_id = gi.user_id
  )
),
user_scoped_devices AS (
  SELECT iu.policy_id, du.device_id
  FROM included_users iu
  JOIN device_user du ON du.user_id = iu.user_id AND du.organization_id = ${input.organizationId}
  JOIN tenant_devices td ON td.device_id = du.device_id
  WHERE NOT EXISTS (
    SELECT 1 FROM excluded_devices ed
    WHERE ed.policy_id = iu.policy_id AND ed.device_id = du.device_id
  )
),
scoped_devices AS (
  SELECT policy_id, device_id FROM direct_scoped_devices
  UNION
  SELECT policy_id, device_id FROM user_scoped_devices
),
device_counts AS (
  SELECT p.policy_id,
    COUNT(DISTINCT sd.device_id) AS scoped_devices,
    COUNT(DISTINCT CASE
      WHEN td.proto = 'apple' AND (td.declaration_mode IS NULL OR td.declaration_mode <> 'legacy')
      THEN sd.device_id
    END) AS tracked_devices,
    COUNT(DISTINCT CASE
      WHEN td.proto = 'apple' AND td.declaration_mode = 'legacy'
      THEN sd.device_id
    END) AS legacy_devices
  FROM page_policies p
  LEFT JOIN scoped_devices sd ON sd.policy_id = p.policy_id
  LEFT JOIN tenant_devices td ON td.device_id = sd.device_id
  GROUP BY p.policy_id
),
user_counts AS (
  SELECT p.policy_id, COUNT(DISTINCT iu.user_id) AS scoped_users
  FROM page_policies p
  LEFT JOIN included_users iu ON iu.policy_id = p.policy_id
  GROUP BY p.policy_id
),
scoped_apple_devices AS (
  SELECT sd.policy_id, sd.device_id
  FROM scoped_devices sd
  JOIN tenant_devices td ON td.device_id = sd.device_id
  WHERE td.proto = 'apple' AND (td.declaration_mode IS NULL OR td.declaration_mode <> 'legacy')
),
configurations AS (
  ${configurationRows(input.configurations)}
),
kind_status AS (
  SELECT sad.policy_id, sad.device_id, c.kind,
    CASE
      WHEN decl.identifier IS NULL THEN
        CASE WHEN EXISTS (
          SELECT 1 FROM device_declaration other
          WHERE other.device_id = sad.device_id
            AND BINARY CASE
              WHEN LOCATE(':', other.identifier) = 0 THEN ''
              ELSE SUBSTRING(other.identifier, LOCATE(':', other.identifier) + 1)
            END = BINARY c.kind
            AND BINARY SUBSTRING_INDEX(other.identifier, ':', 1) <> BINARY sad.policy_id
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
  FROM scoped_apple_devices sad
  JOIN configurations c ON c.policy_id = sad.policy_id
  -- Identifier and token comparisons are forced binary: the resolver compares
  -- JavaScript strings exactly, while a case-insensitive database collation
  -- would otherwise treat two identifiers or hashes as equal.
  LEFT JOIN device_declaration decl
    ON decl.device_id = sad.device_id
    AND BINARY decl.identifier = BINARY CONCAT(sad.policy_id, ':', c.kind)
),
device_delivery AS (
  SELECT policy_id, device_id,
    SUM(outcome = 'failed') AS failed_kinds,
    SUM(outcome = 'delivered') AS delivered_kinds,
    SUM(outcome = 'overridden') AS overridden_kinds,
    COUNT(*) AS total_kinds
  FROM kind_status
  GROUP BY policy_id, device_id
),
device_state AS (
  SELECT policy_id, device_id,
    CASE
      WHEN failed_kinds > 0 THEN 'failed'
      WHEN total_kinds > 0 AND delivered_kinds = total_kinds THEN 'delivered'
      WHEN total_kinds > 0 AND overridden_kinds = total_kinds THEN 'not-applicable'
      ELSE 'pending'
    END AS status
  FROM device_delivery
),
delivery_counts AS (
  SELECT policy_id,
    SUM(status = 'failed') AS failed_devices,
    SUM(status = 'delivered') AS delivered_devices,
    SUM(status = 'not-applicable') AS overridden_devices,
    SUM(status = 'pending') AS pending_devices
  FROM device_state
  GROUP BY policy_id
)
SELECT
  p.policy_id AS policyId,
  COALESCE(dc.scoped_devices, 0) AS scopedDevices,
  COALESCE(uc.scoped_users, 0) AS scopedUsers,
  COALESCE(dc.tracked_devices, 0) AS trackedDevices,
  COALESCE(dc.legacy_devices, 0) AS legacyDevices,
  COALESCE(del.failed_devices, 0) AS failedDevices,
  COALESCE(del.delivered_devices, 0) AS deliveredDevices,
  COALESCE(del.overridden_devices, 0) AS overriddenDevices,
  COALESCE(del.pending_devices, 0) AS pendingDevices
FROM page_policies p
LEFT JOIN device_counts dc ON dc.policy_id = p.policy_id
LEFT JOIN user_counts uc ON uc.policy_id = p.policy_id
LEFT JOIN delivery_counts del ON del.policy_id = p.policy_id
`;

const count = (value: unknown): number => {
  const parsed = typeof value === "number" ? value : Number(value);

  return Number.isFinite(parsed) ? parsed : 0;
};

/** Values MySQL returns for a raw aggregate row. */
export type RawPolicyAggregateValue = string | number | bigint | boolean | null | undefined;

/** A raw MySQL row keyed by the aliases in {@link buildPolicySummaryQuery}. */
export type RawPolicyAggregateRow = Record<string, RawPolicyAggregateValue>;

/** Normalise a raw MySQL aggregate row. */
export const policyAggregateRow = (row: RawPolicyAggregateRow): PolicyAggregateRow => ({
  policyId: String(row.policyId ?? ""),
  scopedDevices: count(row.scopedDevices),
  scopedUsers: count(row.scopedUsers),
  trackedDevices: count(row.trackedDevices),
  legacyDevices: count(row.legacyDevices),
  deliveredDevices: count(row.deliveredDevices),
  failedDevices: count(row.failedDevices),
  overriddenDevices: count(row.overriddenDevices),
  pendingDevices: count(row.pendingDevices),
});

const emptyAggregate = (): Omit<PolicyAggregateRow, "policyId"> => ({
  scopedDevices: 0,
  scopedUsers: 0,
  trackedDevices: 0,
  legacyDevices: 0,
  deliveredDevices: 0,
  failedDevices: 0,
  overriddenDevices: 0,
  pendingDevices: 0,
});

/**
 * The resolver's delivery rollup, fed by aggregate counts instead of device
 * rows. This is intentionally the same state machine as
 * `derivePolicyDelivery`; the two are covered by a parity test.
 */
export const policyDeliveryFromAggregate = (input: {
  readonly version: number | null;
  /** Declarable Apple device kinds only, not every configuration on the policy. */
  readonly declarableConfigurations: number;
  readonly hasUserScopedConfigurations: boolean;
  readonly aggregate: Omit<PolicyAggregateRow, "policyId">;
}): PolicyDeliveryInfo => {
  const {
    scopedDevices,
    trackedDevices,
    legacyDevices,
    deliveredDevices,
    failedDevices,
    overriddenDevices,
    pendingDevices,
  } = input.aggregate;

  const results = {
    version: input.version,
    scopedDevices,
    trackedDevices,
    legacyDevices,
    overriddenDevices,
    deliveredDevices,
    failedDevices,
    pendingDevices,
  };

  const state = (value: PolicyDeliveryInfo["state"]): PolicyDeliveryInfo => ({
    state: value,
    ...results,
  });

  if (input.version === null) return state("never-deployed");

  if (scopedDevices === 0) return state("no-devices");

  if (trackedDevices === 0) return state("not-tracked");

  if (input.declarableConfigurations === 0)
    return state(input.hasUserScopedConfigurations ? "user-channel" : "no-configurations");

  const applicableDevices = trackedDevices - overriddenDevices;

  if (applicableDevices === 0) return state("not-applicable");

  if (deliveredDevices === applicableDevices) return state("delivered");

  if (deliveredDevices > 0) return state("partial");

  if (failedDevices > 0) return state("failed");

  return state("pending");
};

export const emptyPolicyAggregate = emptyAggregate;

/** The projected policy columns the list already had before enrichment. */
export type PolicySummaryBaseRow = {
  readonly id: string;
  readonly name: string;
  readonly notes: string | null;
  readonly priority: number;
  readonly enabled: boolean;
  readonly createdAt: string;
  readonly updatedAt: string;
};

/** One enriched list row, with the plain string id the HTTP boundary expects. */
export type PolicySummaryRow = PolicySummaryBaseRow & {
  readonly configurationCount: number;
  readonly userConfigurationCount: number;
  readonly scopedDeviceCount: number;
  readonly scopedUserCount: number;
  readonly delivery: PolicyDeliveryInfo;
};

/** A configuration column projection; the payload is deliberately absent. */
export type PolicyPageConfigurationRow = {
  readonly policyId: string;
  readonly kind: string;
  readonly scope: "device" | "user";
  readonly hash: string;
  readonly data?: unknown;
  /** MySQL returns the JSON_SEARCH predicate as 1/0. */
  readonly hasVariables: number | boolean;
};

/**
 * Merge page-bounded projections with the grouped aggregate rows.
 *
 * This is the pure half of the aggregate path: it classifies the page's
 * configuration kinds, counts them, and feeds the aggregate into the delivery
 * state machine. It is tested directly because the in-memory database cannot
 * express the join/group-by query.
 */
export const policySummariesFromAggregate = (input: {
  readonly policyIds: ReadonlyArray<string>;
  readonly baseRows: ReadonlyArray<PolicySummaryBaseRow>;
  readonly configurationRows: ReadonlyArray<PolicyPageConfigurationRow>;
  readonly deployments: ReadonlyArray<{
    readonly policyId: string;
    readonly value: number | string | bigint | null;
  }>;
  readonly aggregates: ReadonlyArray<PolicyAggregateRow>;
}): ReadonlyArray<PolicySummaryRow> => {
  const baseById = new Map(input.baseRows.map((row) => [row.id, row]));
  const aggregates = new Map(input.aggregates.map((row) => [row.policyId, row]));
  const versions = new Map(input.deployments.map((row) => [row.policyId, Number(row.value)]));

  const configurationCounts = new Map<string, number>();
  const userConfigurationCounts = new Map<string, number>();
  const declarableCounts = new Map<string, number>();

  for (const configuration of input.configurationRows) {
    configurationCounts.set(
      configuration.policyId,
      (configurationCounts.get(configuration.policyId) ?? 0) + 1,
    );

    if (configuration.scope === "user") {
      userConfigurationCounts.set(
        configuration.policyId,
        (userConfigurationCounts.get(configuration.policyId) ?? 0) + 1,
      );
      continue;
    }

    if (!isDeclarableAppleKind(configuration.kind, configuration.data)) continue;

    declarableCounts.set(
      configuration.policyId,
      (declarableCounts.get(configuration.policyId) ?? 0) + 1,
    );
  }

  return input.policyIds.map((policyId) => {
    const base = baseById.get(policyId);

    if (!base) throw new Error(`Missing projected policy row for ${policyId}`);

    const aggregate = aggregates.get(policyId) ?? { policyId, ...emptyAggregate() };

    return {
      ...base,
      configurationCount: configurationCounts.get(policyId) ?? 0,
      userConfigurationCount: userConfigurationCounts.get(policyId) ?? 0,
      scopedDeviceCount: aggregate.scopedDevices,
      scopedUserCount: aggregate.scopedUsers,
      delivery: policyDeliveryFromAggregate({
        version: versions.get(policyId) ?? null,
        declarableConfigurations: declarableCounts.get(policyId) ?? 0,
        hasUserScopedConfigurations: (userConfigurationCounts.get(policyId) ?? 0) > 0,
        aggregate,
      }),
    };
  });
};
