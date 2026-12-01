import { describe, expect, it } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import {
  buildPolicyDeploymentCountsQuery,
  buildPolicyDeploymentDevicesQuery,
  buildPolicyDeploymentFailedKindsQuery,
  policyDeploymentAggregate,
  policyDeploymentDeviceFromRow,
  policyDeploymentStateFromAggregate,
} from "@mattrax/enterprise-api";
import type { DeploymentQueryInput } from "@mattrax/enterprise-api";

const input = (overrides: Partial<DeploymentQueryInput> = {}): DeploymentQueryInput => ({
  organizationId: "org-1",
  policyId: "policy-1",
  configurations: [
    { kind: "mttx.apple.declaration.files", hash: "h1", hasVariables: false, legacy: false },
    { kind: "mttx.apple.custom.legacy", hash: "h2", hasVariables: false, legacy: true },
  ],
  limit: 25,
  offset: 50,
  ...overrides,
});

describe("policy deployment query shape", () => {
  it("derives scope, evidence and page totals in one statement", () => {
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicyDeploymentDevicesQuery(input()),
    );

    for (const cte of [
      "tenant_devices",
      "scoped_devices",
      "out_of_scope_devices",
      "kind_status",
      "device_rows",
    ])
      expect(compiled.sql).toContain(cte);

    expect(compiled.sql).toContain("COUNT(*) OVER () AS totalCount");
    expect(compiled.sql).toContain("SUM(status = 'failed') OVER () AS failedCount");
    expect(compiled.sql).toContain("LIMIT ? OFFSET ?");
    expect(compiled.params.slice(-2)).toEqual([25, 50]);
  });

  it("keeps exact totals available without a page", () => {
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicyDeploymentCountsQuery(input()),
    );

    expect(compiled.sql).toContain("FROM device_rows");
    expect(compiled.sql).not.toContain("LIMIT");
    expect(compiled.sql).toContain("AS totalCount");
    expect(compiled.sql).toContain("AS scopedCount");
  });

  it("fetches failing kinds for the page instead of aggregating them", () => {
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicyDeploymentFailedKindsQuery(input(), ["device-1", "device-2"]),
    );

    expect(compiled.sql).toContain("kind_status ks");
    expect(compiled.sql).toContain("FROM page_devices ed");
    expect(compiled.sql).toContain("ks.outcome = 'failed'");
    expect(compiled.sql).toContain("ORDER BY ks.device_id, ks.ordinal");
    expect(compiled.sql).not.toContain("GROUP_CONCAT");
    // The body is page-bounded: no scope CTEs or fleet-wide evidence set.
    expect(compiled.sql).not.toContain("scoped_devices");
    expect(compiled.sql).not.toContain("evidence_devices");
    expect(compiled.params).toEqual(expect.arrayContaining(["device-1", "device-2"]));
  });

  it("represents an empty configuration list as an empty CTE", () => {
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicyDeploymentDevicesQuery(input({ configurations: [] })),
    );

    expect(compiled.sql).toContain("WHERE 1 = 0");
    expect(compiled.sql).not.toContain("UNION ALL SELECT ?");
  });
});

describe("policy deployment SQL row mapping", () => {
  it("maps a failed row through the shared reason wording", () => {
    expect(
      policyDeploymentDeviceFromRow(
        {
          deviceId: "device-1",
          name: "Device 1",
          proto: "apple",
          status: "failed",
          applicableKinds: 2,
          deliveredKinds: 1,
          lastEvidenceAt: new Date("2026-11-20T10:01:00.000Z"),
        },
        {
          declarableConfigurations: 2,
          deviceConfigurationCount: 2,
          hasUserScopedConfigurations: false,
          failedKinds: ["mttx.apple.declaration.files"],
        },
      ),
    ).toEqual({
      deviceId: "device-1",
      name: "Device 1",
      platform: "apple",
      status: "failed",
      applicableKinds: 2,
      deliveredKinds: 1,
      lastEvidenceAt: "2026-11-20T10:01:00.000Z",
      reason: "Invalid declaration: mttx.apple.declaration.files.",
    });
  });

  it("uses a generic reason when a failed row has no kind detail", () => {
    expect(
      policyDeploymentDeviceFromRow(
        {
          deviceId: "device-1",
          name: "Device 1",
          proto: "apple",
          status: "failed",
          applicableKinds: 1,
          deliveredKinds: 0,
          lastEvidenceAt: null,
        },
        {
          declarableConfigurations: 1,
          deviceConfigurationCount: 1,
          hasUserScopedConfigurations: false,
          failedKinds: [],
        },
      ).reason,
    ).toBe("This device reports an invalid declaration for this version.");
  });

  it("distinguishes a user-channel-only version from non-Apple kinds", () => {
    const row = {
      deviceId: "device-1",
      name: "Device 1",
      proto: "apple",
      status: "not-applicable",
      applicableKinds: 0,
      deliveredKinds: 0,
      lastEvidenceAt: null,
    };

    expect(
      policyDeploymentDeviceFromRow(row, {
        declarableConfigurations: 0,
        deviceConfigurationCount: 0,
        hasUserScopedConfigurations: true,
      }).reason,
    ).toBe("This policy only has user-channel settings.");

    expect(
      policyDeploymentDeviceFromRow(row, {
        declarableConfigurations: 0,
        deviceConfigurationCount: 2,
        hasUserScopedConfigurations: true,
      }).reason,
    ).toBe("This version has no Apple configuration kinds.");
  });

  it("maps legacy and platform rows without inventing evidence", () => {
    expect(
      policyDeploymentDeviceFromRow(
        {
          deviceId: "device-2",
          name: "Legacy",
          proto: "apple",
          status: "untracked",
          applicableKinds: 0,
          deliveredKinds: 0,
          lastEvidenceAt: null,
        },
        {
          declarableConfigurations: 2,
          deviceConfigurationCount: 2,
          hasUserScopedConfigurations: false,
        },
      ),
    ).toMatchObject({
      platform: "apple",
      reason: "Legacy profiles do not report declaration status.",
      lastEvidenceAt: null,
    });

    expect(
      policyDeploymentDeviceFromRow(
        {
          deviceId: "device-3",
          name: "Windows",
          proto: "win",
          status: "untracked",
          applicableKinds: 0,
          deliveredKinds: 0,
          lastEvidenceAt: null,
        },
        {
          declarableConfigurations: 0,
          deviceConfigurationCount: 0,
          hasUserScopedConfigurations: true,
        },
      ),
    ).toMatchObject({
      platform: "windows",
      reason: "Windows does not report declaration status.",
    });
  });
});

describe("policy deployment aggregate state", () => {
  it("applies the resolver's state order to aggregate counts", () => {
    const counts = policyDeploymentAggregate({
      totalCount: 4,
      scopedCount: 4,
      trackedCount: 2,
      deliveredCount: 1,
      pendingCount: 1,
      failedCount: 0,
      notApplicableCount: 0,
      untrackedCount: 2,
      notInScopeCount: 0,
    });

    expect(counts.counts).toEqual({
      total: 4,
      scoped: 4,
      delivered: 1,
      pending: 1,
      failed: 0,
      notApplicable: 0,
      untracked: 2,
      notInScope: 0,
    });

    expect(
      policyDeploymentStateFromAggregate({
        declarableConfigurations: 2,
        hasUserScopedConfigurations: false,
        counts: counts.counts,
        tracked: counts.tracked,
      }),
    ).toBe("partial");

    expect(
      policyDeploymentStateFromAggregate({
        declarableConfigurations: 0,
        hasUserScopedConfigurations: true,
        counts: counts.counts,
        tracked: 0,
      }),
    ).toBe("user-channel");
  });
});
