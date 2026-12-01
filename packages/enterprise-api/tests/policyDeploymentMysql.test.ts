import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import {
  buildPolicyDeploymentCountsQuery,
  buildPolicyDeploymentDevicesQuery,
  buildPolicyDeploymentFailedKindsQuery,
  policyDeploymentAggregate,
  policyDeploymentDeviceFromRow,
  policyDeploymentFailedKindsByDevice,
  policyDeploymentStateFromAggregate,
  resolvePolicyDeployment,
  resolvePolicyScopes,
} from "@mattrax/enterprise-api";
import type {
  DeploymentConfiguration,
  DeploymentQueryInput,
  RawDeploymentRow,
} from "@mattrax/enterprise-api";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import { createPolicyDeploymentMysqlTables } from "./policyDeploymentMysqlSchema.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";

const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

const organizationId = "org-1";
const policyId = "policy-1";

type DeviceSeed = {
  id: string;
  proto: "apple" | "win" | "android";
  declarationMode?: "ddm" | "legacy";
  /** Defaults to the lowercased id; set to exercise ordering. */
  name?: string;
};

const devices: ReadonlyArray<DeviceSeed> = [
  { id: "d1", proto: "apple" },
  { id: "d2", proto: "apple", declarationMode: "legacy" },
  { id: "d3", proto: "win" },
  { id: "d4", proto: "apple" },
  { id: "d5", proto: "apple" },
  { id: "d6", proto: "apple" },
  { id: "d7", proto: "apple" },
  { id: "d8", proto: "apple" },
  { id: "d9", proto: "apple" },
  { id: "d10", proto: "apple" },
  { id: "d11", proto: "apple" },
  { id: "d12", proto: "apple", name: "Éclair" },
  { id: "d13", proto: "apple" },
  { id: "d14", proto: "apple" },
  { id: "d15", proto: "apple" },
  { id: "d16", proto: "apple" },
  { id: "d17", proto: "android" },
  { id: "d18", proto: "apple" },
  { id: "d19", proto: "apple" },
  { id: "d20", proto: "apple", name: "eclair" },
];

const k1 = "mttx.apple.declaration.k1";
const k2 = "mttx.apple.custom.k2";
const k3 = "mttx.apple.declaration.k3";
const k4 = "mttx.apple.declaration.k4";

const configurations: ReadonlyArray<DeploymentConfiguration> = [
  { kind: k1, hash: "h1", hasVariables: false, legacy: false },
  { kind: k2, hash: "h2", hasVariables: false, legacy: true },
  { kind: k3, hash: "h3", hasVariables: false, legacy: false },
  { kind: k4, hash: "h4", hasVariables: true, legacy: false },
];

type DeclarationSeed = {
  deviceId: string;
  identifier: string;
  valid: string;
  active: boolean;
  serverToken: string | null;
  updatedAt: string;
};

const at = (minute: number) => `2026-11-20 10:${String(minute).padStart(2, "0")}:00.000`;

const declaration = (
  deviceId: string,
  policy: string,
  kind: string,
  options: { valid?: string; active?: boolean; token?: string | null; minute?: number } = {},
): DeclarationSeed => ({
  deviceId,
  identifier: `${policy}:${kind}`,
  valid: options.valid ?? "valid",
  active: options.active ?? true,
  serverToken: options.token ?? null,
  updatedAt: at(options.minute ?? 1),
});

const declarations: ReadonlyArray<DeclarationSeed> = [
  // Delivered: every kind current and valid.
  declaration("d1", policyId, k1, { token: "h1", minute: 1 }),
  declaration("d1", policyId, k2, { minute: 2 }),
  declaration("d1", policyId, k3, { token: "h3", minute: 3 }),
  declaration("d1", policyId, k4, { token: "resolved", minute: 4 }),
  // Out of scope: group membership was excluded.
  declaration("d4", policyId, k1, { token: "h1", minute: 5 }),
  // Out of scope: only an exclude-mode group reaches it.
  declaration("d5", policyId, k1, { token: "h1", minute: 6 }),
  // Out of scope: direct device exclusion.
  declaration("d6", policyId, k1, { token: "h1", minute: 7 }),
  // Failed: a current invalid report.
  declaration("d7", policyId, k1, { valid: "invalid", token: "h1", minute: 8 }),
  declaration("d7", policyId, k2, { minute: 9 }),
  declaration("d7", policyId, k3, { token: "h3", minute: 10 }),
  declaration("d7", policyId, k4, { token: "resolved", minute: 11 }),
  // Pending: a stale failure is ignored, three of four kinds delivered.
  declaration("d8", policyId, k1, { valid: "invalid", token: "stale", minute: 12 }),
  declaration("d8", policyId, k2, { minute: 13 }),
  declaration("d8", policyId, k3, { token: "h3", minute: 14 }),
  declaration("d8", policyId, k4, { token: "resolved", minute: 15 }),
  // Not applicable: every kind is provided by another policy.
  declaration("d9", "policy-2", k1, { token: "h1", minute: 16 }),
  declaration("d9", "policy-2", k2, { minute: 17 }),
  declaration("d9", "policy-2", k3, { token: "h3", minute: 18 }),
  declaration("d9", "policy-2", k4, { token: "resolved", minute: 19 }),
  // Pending: k3's token is stale and k4 is provided by another policy.
  declaration("d10", policyId, k1, { token: "h1", minute: 20 }),
  declaration("d10", policyId, k2, { minute: 21 }),
  declaration("d10", policyId, k3, { token: "stale", minute: 22 }),
  declaration("d10", "policy-2", k4, { token: "resolved", minute: 23 }),
  // Delivered through a directory user link.
  declaration("d11", policyId, k1, { token: "h1", minute: 24 }),
  declaration("d11", policyId, k2, { minute: 25 }),
  declaration("d11", policyId, k3, { token: "h3", minute: 26 }),
  declaration("d11", policyId, k4, { token: "resolved", minute: 27 }),
  // Out of scope: linked to a disabled user.
  declaration("d13", policyId, k1, { token: "h1", minute: 28 }),
  // Out of scope: linked to a directly excluded user.
  declaration("d14", policyId, k1, { token: "h1", minute: 29 }),
  // Delivered: a null token cannot be compared, so the report counts.
  declaration("d15", policyId, k1, { token: null, minute: 30 }),
  declaration("d15", policyId, k2, { minute: 31 }),
  declaration("d15", policyId, k3, { token: "h3", minute: 32 }),
  declaration("d15", policyId, k4, { token: "resolved", minute: 33 }),
  // Pending: a case-different kind from another policy is not an override.
  declaration("d20", "policy-2", "MTTX.APPLE.DECLARATION.K1", { token: "h1", minute: 34 }),
];

const seed = async (fixture: MysqlFixture) => {
  for (const device of devices)
    await fixture.query(
      "INSERT INTO device (id, organization_id, name, proto) VALUES (?, ?, ?, ?)",
      [device.id, organizationId, device.name ?? device.id.toLowerCase(), device.proto],
    );

  for (const device of devices)
    if (device.proto === "apple")
      await fixture.query("INSERT INTO device_apple (device_id, declaration_mode) VALUES (?, ?)", [
        device.id,
        device.declarationMode ?? "ddm",
      ]);

  for (const [id, disabled] of [
    ["u1", false],
    ["u2", true],
    ["u3", false],
    ["u4", false],
  ] as const)
    await fixture.query("INSERT INTO user (id, organization_id, disabled) VALUES (?, ?, ?)", [
      id,
      organizationId,
      disabled,
    ]);

  for (const id of ["g1", "g2"])
    await fixture.query("INSERT INTO enterprise_group (id, organization_id) VALUES (?, ?)", [
      id,
      organizationId,
    ]);

  // g1 includes the policy; g2 is an exclude-mode assignment.
  await fixture.query(
    "INSERT INTO group_policy (group_id, policy_id, mode) VALUES ('g1', ?, 'include'), ('g2', ?, 'exclude')",
    [policyId, policyId],
  );

  for (const [groupId, deviceId] of [
    ["g1", "d4"],
    ["g1", "d6"],
    ["g1", "d18"],
    ["g2", "d5"],
    ["g2", "d15"],
    ["g2", "d16"],
  ] as const)
    await fixture.query("INSERT INTO group_device (group_id, device_id) VALUES (?, ?)", [
      groupId,
      deviceId,
    ]);

  // The write path deletes the membership row when an exclusion is set; the
  // query also applies the exclusion row so a stale row cannot leak a device.
  await fixture.query(
    "INSERT INTO group_exclusion (group_id, target, target_id) VALUES ('g1', 'device', 'd4'), ('g1', 'device', 'd18')",
  );

  for (const [deviceId, mode] of [
    ["d1", "include"],
    ["d2", "include"],
    ["d3", "include"],
    ["d6", "exclude"],
    ["d7", "include"],
    ["d8", "include"],
    ["d9", "include"],
    ["d10", "include"],
    ["d15", "include"],
    ["d17", "include"],
    ["d20", "include"],
  ] as const)
    await fixture.query("INSERT INTO device_policy (device_id, policy_id, mode) VALUES (?, ?, ?)", [
      deviceId,
      policyId,
      mode,
    ]);

  for (const [userId, mode] of [
    ["u1", "include"],
    ["u2", "include"],
    ["u3", "include"],
    ["u4", "exclude"],
  ] as const)
    await fixture.query(
      "INSERT INTO user_policy (organization_id, user_id, policy_id, mode) VALUES (?, ?, ?, ?)",
      [organizationId, userId, policyId, mode],
    );

  for (const [groupId, userId] of [
    ["ug1", "u3"],
    ["ug1", "u4"],
    ["ug2", "u3"],
  ] as const)
    await fixture.query("INSERT INTO user_group_member (group_id, user_id) VALUES (?, ?)", [
      groupId,
      userId,
    ]);

  await fixture.query(
    "INSERT INTO user_group_policy (organization_id, group_id, policy_id, mode) VALUES (?, 'ug1', ?, 'include'), (?, 'ug2', ?, 'exclude')",
    [organizationId, policyId, organizationId, policyId],
  );

  for (const [deviceId, userId] of [
    ["d11", "u1"],
    ["d13", "u2"],
    ["d12", "u3"],
    ["d14", "u4"],
  ] as const)
    await fixture.query(
      "INSERT INTO device_user (organization_id, device_id, user_id) VALUES (?, ?, ?)",
      [organizationId, deviceId, userId],
    );

  for (const row of declarations)
    await fixture.query(
      "INSERT INTO device_declaration (device_id, identifier, valid, active, server_token, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
      [row.deviceId, row.identifier, row.valid, row.active, row.serverToken, row.updatedAt],
    );

  await fixture.query(
    "INSERT INTO device_command (device_id, request_type, status, updated_at) VALUES ('d2', 'InstallProfile', 'succeeded', ?), ('d2', 'InstallProfile', 'failed', ?), ('d2', 'InstallProfile', 'succeeded', ?)",
    [at(10), at(40), at(20)],
  );
};

const queryInput = (limit: number, offset: number): DeploymentQueryInput => ({
  organizationId,
  policyId,
  configurations,
  limit,
  offset,
});

/** Failed kinds for a page, mirroring the handler's page-keyed read. */
const failedKindsFor = async (
  fixture: MysqlFixture,
  input: DeploymentQueryInput,
  rows: ReadonlyArray<RawDeploymentRow>,
) => {
  if (!rows.some((row) => String(row.status) === "failed")) return undefined;

  const compiled = new MySqlDialect().sqlToQuery(
    buildPolicyDeploymentFailedKindsQuery(
      input,
      rows.map((row) => String(row.deviceId)),
    ),
  );
  const kinds = await fixture.query(compiled.sql, compiled.params);

  return policyDeploymentFailedKindsByDevice(kinds);
};

/** The handler's in-memory input, assembled from the same seed. */
const expectedResolution = () => {
  const known = new Set(devices.map((device) => device.id));
  const scope = resolvePolicyScopes({
    policyIds: [policyId],
    devices: devices.map((device) => ({ id: device.id })),
    groupAssignments: [
      { policyId, groupId: "g1", mode: "include" as const },
      { policyId, groupId: "g2", mode: "exclude" as const },
    ],
    // The seeded rows for d4/d18 are the stale membership the exclusion is
    // meant to suppress; the handler's real load would not see them.
    groupMembers: [
      { groupId: "g1", deviceId: "d6" },
      { groupId: "g2", deviceId: "d5" },
      { groupId: "g2", deviceId: "d15" },
      { groupId: "g2", deviceId: "d16" },
    ],
    deviceAssignments: [
      { policyId, deviceId: "d1", mode: "include" as const },
      { policyId, deviceId: "d2", mode: "include" as const },
      { policyId, deviceId: "d3", mode: "include" as const },
      { policyId, deviceId: "d6", mode: "exclude" as const },
      { policyId, deviceId: "d7", mode: "include" as const },
      { policyId, deviceId: "d8", mode: "include" as const },
      { policyId, deviceId: "d9", mode: "include" as const },
      { policyId, deviceId: "d10", mode: "include" as const },
      { policyId, deviceId: "d15", mode: "include" as const },
      { policyId, deviceId: "d17", mode: "include" as const },
      { policyId, deviceId: "d20", mode: "include" as const },
    ],
    userAssignments: [
      { policyId, userId: "u1", mode: "include" as const },
      { policyId, userId: "u2", mode: "include" as const },
      { policyId, userId: "u3", mode: "include" as const },
      { policyId, userId: "u4", mode: "exclude" as const },
    ],
    userGroupAssignments: [
      { policyId, groupId: "ug1", mode: "include" as const },
      { policyId, groupId: "ug2", mode: "exclude" as const },
    ],
    userGroupMembers: [
      { groupId: "ug1", userId: "u3" },
      { groupId: "ug1", userId: "u4" },
      { groupId: "ug2", userId: "u3" },
    ],
    deviceUsers: [
      { deviceId: "d11", userId: "u1" },
      { deviceId: "d13", userId: "u2" },
      { deviceId: "d12", userId: "u3" },
      { deviceId: "d14", userId: "u4" },
    ],
    activeUserIds: new Set(["u1", "u3", "u4"]),
  }).get(policyId)!;

  const resolvedDevices = devices.map((device) => ({
    id: device.id,
    name: device.name ?? device.id.toLowerCase(),
    proto: device.proto,
    declarationMode: device.declarationMode,
  }));

  return resolvePolicyDeployment({
    policyId,
    version: 1,
    configurations,
    devices: resolvedDevices.filter((device) => scope.deviceIds.has(device.id)),
    outOfScopeDevices: resolvedDevices.filter(
      (device) => device.proto === "apple" && !scope.deviceIds.has(device.id),
    ),
    declarations: declarations.flatMap((row) =>
      known.has(row.deviceId)
        ? [{ ...row, updatedAt: new Date(row.updatedAt + "Z").toISOString() }]
        : [],
    ),
    commands: [
      {
        deviceId: "d2",
        requestType: "InstallProfile",
        status: "succeeded",
        updatedAt: new Date(at(10) + "Z").toISOString(),
      },
      {
        deviceId: "d2",
        requestType: "InstallProfile",
        status: "failed",
        updatedAt: new Date(at(40) + "Z").toISOString(),
      },
      {
        deviceId: "d2",
        requestType: "InstallProfile",
        status: "succeeded",
        updatedAt: new Date(at(20) + "Z").toISOString(),
      },
    ],
  });
};

describe.skipIf(!enabled)("policy deployment set-based query on MySQL", () => {
  let fixture: MysqlFixture | undefined;

  beforeAll(async () => {
    fixture = await startMysqlFixture();
    if (!fixture) return;

    await createPolicyDeploymentMysqlTables(fixture);
    await seed(fixture);
  }, 60_000);

  afterAll(async () => {
    await fixture?.dispose();
  });

  it("matches the resolver for pages, counts, evidence and reasons", async () => {
    if (!fixture) throw new Error("MySQL fixture unavailable");

    const expected = expectedResolution();

    // Pin the scenarios this parity suite covers so a seed regression cannot
    // make both the resolver and the query agree on an untested page.
    expect(expected.counts).toEqual({
      total: 17,
      scoped: 12,
      delivered: 3,
      pending: 4,
      failed: 1,
      notApplicable: 1,
      untracked: 3,
      notInScope: 5,
    });
    expect(expected.state).toBe("partial");

    // The production driver executes through prepared statements. Exercise
    // that path once; the fixture's prepared-statement handle cannot be reused
    // for a second execute on the same connection, so later pages use the text
    // protocol with the same compiled SQL.
    const first = new MySqlDialect().sqlToQuery(
      buildPolicyDeploymentDevicesQuery(queryInput(3, 0)),
    );
    const prepared = await fixture.execute(first.sql, first.params);
    const firstText = await fixture.query(first.sql, first.params);

    expect(prepared.map((row) => String(row.deviceId))).toEqual(
      firstText.map((row) => String(row.deviceId)),
    );

    for (const offset of [0, 3, 6, 9, 12, 15, 30]) {
      const compiled = new MySqlDialect().sqlToQuery(
        buildPolicyDeploymentDevicesQuery(queryInput(3, offset)),
      );
      const rows = await fixture.query(compiled.sql, compiled.params);

      const aggregateRow = rows[0];

      if (!aggregateRow) {
        const countQuery = new MySqlDialect().sqlToQuery(
          buildPolicyDeploymentCountsQuery(queryInput(3, offset)),
        );
        const countRows = await fixture.query(countQuery.sql, countQuery.params);

        expect(policyDeploymentAggregate(countRows[0]!).counts).toEqual(expected.counts);
        expect(rows.map((row) => row.deviceId)).toEqual([]);
        continue;
      }

      const aggregate = policyDeploymentAggregate(aggregateRow);
      const failedKinds = await failedKindsFor(fixture, queryInput(3, offset), rows);
      const devicesFromSql = rows.map((row) =>
        policyDeploymentDeviceFromRow(row, {
          declarableConfigurations: configurations.length,
          deviceConfigurationCount: configurations.length,
          hasUserScopedConfigurations: false,
          failedKinds: failedKinds?.get(String(row.deviceId)),
        }),
      );

      expect(aggregate.counts).toEqual(expected.counts);
      expect(
        policyDeploymentStateFromAggregate({
          declarableConfigurations: configurations.length,
          hasUserScopedConfigurations: false,
          counts: aggregate.counts,
          tracked: aggregate.tracked,
        }),
      ).toBe(expected.state);
      expect(devicesFromSql).toEqual(
        expected.devices.slice(offset, offset + 3).map((device) => ({
          ...device,
          deviceId: String(device.deviceId),
        })),
      );
    }
  });

  it("returns the same rows when the page size covers the fleet", async () => {
    if (!fixture) throw new Error("MySQL fixture unavailable");

    const expected = expectedResolution();
    const compiled = new MySqlDialect().sqlToQuery(
      buildPolicyDeploymentDevicesQuery(queryInput(100, 0)),
    );
    const rows = await fixture.query(compiled.sql, compiled.params);
    const failedKinds = await failedKindsFor(fixture, queryInput(100, 0), rows);

    expect(
      rows.map((row) =>
        policyDeploymentDeviceFromRow(row, {
          declarableConfigurations: configurations.length,
          deviceConfigurationCount: configurations.length,
          hasUserScopedConfigurations: false,
          failedKinds: failedKinds?.get(String(row.deviceId)),
        }),
      ),
    ).toEqual(expected.devices.map((device) => ({ ...device, deviceId: String(device.deviceId) })));
  });

  it("returns every failing kind without GROUP_CONCAT truncation", async () => {
    if (!fixture) throw new Error("MySQL fixture unavailable");

    const widePolicyId = "policy-wide";
    const wideConfigurations = Array.from({ length: 40 }, (_, index) => ({
      kind: `mttx.apple.declaration.files.kind${String(index).padStart(2, "0")}`,
      hash: `wide-hash-${index}`,
      hasVariables: false,
      legacy: false,
    }));

    await fixture.query(
      "INSERT INTO device (id, organization_id, name, proto) VALUES ('wide-device', ?, 'wide-device', 'apple')",
      [organizationId],
    );
    await fixture.query(
      "INSERT INTO device_apple (device_id, declaration_mode) VALUES ('wide-device', 'ddm')",
    );
    await fixture.query(
      "INSERT INTO device_policy (device_id, policy_id, mode) VALUES ('wide-device', ?, 'include')",
      [widePolicyId],
    );

    for (const configuration of wideConfigurations)
      await fixture.query(
        "INSERT INTO device_declaration (device_id, identifier, valid, active, server_token, updated_at) VALUES ('wide-device', ?, 'invalid', 1, ?, ?)",
        [`${widePolicyId}:${configuration.kind}`, configuration.hash, at(50)],
      );

    const input: DeploymentQueryInput = {
      organizationId,
      policyId: widePolicyId,
      configurations: wideConfigurations,
      limit: 10,
      offset: 0,
    };
    const compiled = new MySqlDialect().sqlToQuery(buildPolicyDeploymentDevicesQuery(input));
    const rows = await fixture.query(compiled.sql, compiled.params);
    const failedKinds = await failedKindsFor(fixture, input, rows);
    const [device] = rows.map((row) =>
      policyDeploymentDeviceFromRow(row, {
        declarableConfigurations: wideConfigurations.length,
        deviceConfigurationCount: wideConfigurations.length,
        hasUserScopedConfigurations: false,
        failedKinds: failedKinds?.get(String(row.deviceId)),
      }),
    );

    expect(device?.status).toBe("failed");
    expect(device?.reason.length).toBeGreaterThan(1024);

    for (const configuration of wideConfigurations)
      expect(device?.reason).toContain(configuration.kind);
  });
});
