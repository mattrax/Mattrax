import { describe, expect, it } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import type { PolicyDeliveryInfo } from "@mattrax/enterprise-domain";
import type { PolicySummaryConfiguration } from "@mattrax/enterprise-api";
import {
  buildPolicySummaryQuery,
  derivePolicyDelivery,
  isDeclarableAppleKind,
  emptyPolicyAggregate,
  policyAggregateRow,
  policyDeliveryFromAggregate,
  policySummariesFromAggregate,
} from "@mattrax/enterprise-api";

const appleDevice = (id: string, declarationMode?: "ddm" | "legacy") => ({
  id,
  proto: "apple",
  declarationMode,
});

const declaration = (
  deviceId: string,
  identifier: string,
  options: { valid?: string; active?: boolean; serverToken?: string | null } = {},
) => ({
  deviceId,
  identifier,
  valid: options.valid ?? "valid",
  active: options.active ?? true,
  serverToken: options.serverToken ?? "current",
});

const aggregateOf = (info: PolicyDeliveryInfo) => ({
  scopedDevices: info.scopedDevices,
  scopedUsers: 0,
  trackedDevices: info.trackedDevices,
  legacyDevices: info.legacyDevices,
  deliveredDevices: info.deliveredDevices,
  failedDevices: info.failedDevices,
  overriddenDevices: info.overriddenDevices,
  pendingDevices: info.pendingDevices,
});

describe("policyDeliveryFromAggregate", () => {
  const configurations = [{ kind: "mttx.apple.declaration.files", hash: "current" }];

  const parity = (input: {
    version: number | null;
    configurations?: ReadonlyArray<{ kind: string; hash: string; hasVariables?: boolean }>;
    hasUserScopedConfigurations?: boolean;
    devices: ReadonlyArray<{ id: string; proto: string; declarationMode?: "ddm" | "legacy" }>;
    declarations: ReadonlyArray<{
      deviceId: string;
      identifier: string;
      valid: string;
      active: boolean;
      serverToken?: string | null;
    }>;
  }) => {
    const effectiveConfigurations = input.configurations ?? configurations;

    const resolver = derivePolicyDelivery({
      policyId: "policy-1",
      version: input.version,
      configurations: effectiveConfigurations,
      hasUserScopedConfigurations: input.hasUserScopedConfigurations,
      devices: input.devices,
      declarations: input.declarations,
    });

    const aggregate = policyDeliveryFromAggregate({
      version: input.version,
      declarableConfigurations: effectiveConfigurations.filter((row) =>
        isDeclarableAppleKind(row.kind),
      ).length,
      hasUserScopedConfigurations: input.hasUserScopedConfigurations ?? false,
      aggregate: aggregateOf(resolver),
    });

    expect(aggregate).toEqual(resolver);
  };

  it("matches the resolver for every delivery state", () => {
    parity({ version: null, devices: [appleDevice("device-1")], declarations: [] });
    parity({ version: 1, devices: [], declarations: [] });
    parity({ version: 1, devices: [appleDevice("device-1", "legacy")], declarations: [] });
    parity({
      version: 1,
      configurations: [],
      hasUserScopedConfigurations: true,
      devices: [appleDevice("device-1")],
      declarations: [],
    });
    parity({
      version: 1,
      devices: [appleDevice("device-1"), appleDevice("device-2")],
      declarations: [
        declaration("device-1", "policy-1:mttx.apple.declaration.files"),
        declaration("device-2", "policy-1:mttx.apple.declaration.files"),
      ],
    });
    parity({
      version: 1,
      devices: [appleDevice("device-1"), appleDevice("device-2")],
      declarations: [
        declaration("device-1", "policy-1:mttx.apple.declaration.files"),
        declaration("device-2", "policy-1:mttx.apple.declaration.files", { valid: "invalid" }),
      ],
    });
    parity({
      version: 1,
      devices: [appleDevice("device-1"), appleDevice("device-2")],
      declarations: [declaration("device-1", "policy-1:mttx.apple.declaration.files")],
    });
    parity({
      version: 1,
      devices: [appleDevice("device-1")],
      declarations: [declaration("device-1", "policy-2:mttx.apple.declaration.files")],
    });
    parity({
      version: 1,
      devices: [appleDevice("device-1")],
      declarations: [
        declaration("device-1", "policy-1:mttx.apple.declaration.files", { serverToken: "stale" }),
      ],
    });
  });

  it("normalises the raw MySQL aggregate row", () => {
    expect(
      policyAggregateRow({
        policyId: "policy-1",
        scopedDevices: "12",
        scopedUsers: 3,
        trackedDevices: null,
        legacyDevices: undefined,
        deliveredDevices: "9",
        failedDevices: 1,
        overriddenDevices: 0,
        pendingDevices: "2",
      }),
    ).toEqual({
      policyId: "policy-1",
      scopedDevices: 12,
      scopedUsers: 3,
      trackedDevices: 0,
      legacyDevices: 0,
      deliveredDevices: 9,
      failedDevices: 1,
      overriddenDevices: 0,
      pendingDevices: 2,
    });

    expect(emptyPolicyAggregate()).toEqual({
      scopedDevices: 0,
      scopedUsers: 0,
      trackedDevices: 0,
      legacyDevices: 0,
      deliveredDevices: 0,
      failedDevices: 0,
      overriddenDevices: 0,
      pendingDevices: 0,
    });
  });
});

describe("policySummariesFromAggregate", () => {
  const base = (id: string) => ({
    id,
    name: id,
    notes: null,
    priority: 0,
    enabled: true,
    createdAt: "2026-11-01T00:00:00.000Z",
    updatedAt: "2026-11-01T00:00:00.000Z",
  });

  it("groups configuration counts per policy without configuration payloads", () => {
    const rows = policySummariesFromAggregate({
      policyIds: ["policy-1", "policy-2"],
      baseRows: [base("policy-1"), base("policy-2")],
      configurationRows: [
        {
          policyId: "policy-1",
          kind: "mttx.apple.declaration.files",
          scope: "device",
          hash: "hash-1",
          hasVariables: 0,
        },
        {
          policyId: "policy-1",
          kind: "mttx.apple.mail.example",
          scope: "user",
          hash: "hash-2",
          hasVariables: 1,
        },
        {
          policyId: "policy-1",
          kind: "mttx.windows.custom.example",
          scope: "device",
          hash: "hash-3",
          hasVariables: 0,
        },
      ],
      deployments: [{ policyId: "policy-1", value: 4 }],
      aggregates: [
        {
          policyId: "policy-1",
          scopedDevices: 3,
          scopedUsers: 2,
          trackedDevices: 2,
          legacyDevices: 0,
          deliveredDevices: 2,
          failedDevices: 0,
          overriddenDevices: 0,
          pendingDevices: 0,
        },
      ],
    });

    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatchObject({
      id: "policy-1",
      configurationCount: 3,
      userConfigurationCount: 1,
      scopedDeviceCount: 3,
      scopedUserCount: 2,
      delivery: {
        state: "delivered",
        version: 4,
        trackedDevices: 2,
        deliveredDevices: 2,
      },
    });
    // A page policy with no deployment or aggregate still renders a complete
    // row rather than a hole in the list.
    expect(rows[1]).toMatchObject({
      id: "policy-2",
      configurationCount: 0,
      scopedDeviceCount: 0,
      delivery: { state: "never-deployed", version: null },
    });
  });
});

describe("buildPolicySummaryQuery", () => {
  const configurations: ReadonlyArray<PolicySummaryConfiguration> = [
    {
      policyId: "policy-1",
      kind: "mttx.apple.declaration.files",
      hash: "hash-1",
      hasVariables: false,
      legacy: false,
    },
    {
      policyId: "policy-1",
      kind: "mttx.apple.custom.wifi",
      hash: "hash-2",
      hasVariables: true,
      legacy: true,
    },
  ];

  it("compiles to one grouped tenant-scoped query with the policy parameters", () => {
    const query = buildPolicySummaryQuery({
      organizationId: "org-1",
      policyIds: ["policy-1", "policy-2"],
      configurations,
    });
    const compiled = new MySqlDialect().sqlToQuery(query);

    expect(compiled.sql).toContain("WITH page_policies AS");
    expect(compiled.sql).toContain("SELECT ? AS policy_id UNION ALL SELECT ? AS policy_id");
    expect(compiled.sql).toContain("COUNT(DISTINCT sd.device_id) AS scoped_devices");
    expect(compiled.sql).toContain("COUNT(DISTINCT CASE");
    expect(compiled.sql).toContain("NOT EXISTS");
    expect(compiled.sql).toContain("LEFT JOIN device_declaration decl");
    expect(compiled.params).toEqual(
      expect.arrayContaining(["policy-1", "policy-2", "org-1", "hash-1", "hash-2"]),
    );
  });

  it("keeps the query valid with no declarable configurations", () => {
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicySummaryQuery({
        organizationId: "org-1",
        policyIds: ["policy-1"],
        configurations: [],
      }),
    );

    expect(compiled.sql).toContain("WHERE 1 = 0");
    expect(compiled.sql).toContain("FROM page_policies p");
  });

  it("renders an empty id list as NULL instead of an empty IN clause", () => {
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicySummaryQuery({
        organizationId: "org-1",
        policyIds: [],
        configurations: [],
      }),
    );

    expect(compiled.sql).toContain("IN (NULL)");
    expect(compiled.sql).not.toContain("IN ()");
    expect(compiled.sql).toContain("WHERE 1 = 0");
  });
});

describe("App protection declarability", () => {
  const kind = "mttx.appProtection";

  it("is declarable only when it carries an Apple projection", () => {
    expect(isDeclarableAppleKind(kind, { blockCopyPaste: true })).toBe(true);
    expect(isDeclarableAppleKind(kind, { blockSaveAs: true })).toBe(true);
    expect(isDeclarableAppleKind(kind, { requireWorkProfileLock: true })).toBe(false);
    expect(isDeclarableAppleKind(kind, { encryptWorkData: true })).toBe(false);
    expect(isDeclarableAppleKind(kind)).toBe(false);
  });
});

describe("OS update declarability", () => {
  const kind = "mttx.apple.osUpdate.macos";

  it("only treats an enforcing Apple rule as a declaration", () => {
    expect(
      isDeclarableAppleKind(kind, {
        minimumVersion: "15.0",
        enforcement: "enforce",
        deferralDays: 0,
      }),
    ).toBe(true);
    expect(
      isDeclarableAppleKind(kind, {
        minimumVersion: "15.0",
        enforcement: "warn",
        deferralDays: 0,
      }),
    ).toBe(false);
    expect(
      isDeclarableAppleKind(kind, {
        minimumVersion: null,
        enforcement: "off",
        deferralDays: 0,
      }),
    ).toBe(false);
    expect(isDeclarableAppleKind("mttx.windows.osUpdate", { enforcement: "enforce" })).toBe(false);
  });
});
