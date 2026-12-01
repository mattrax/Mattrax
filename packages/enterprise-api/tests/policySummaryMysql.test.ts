import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import type { PolicySummaryConfiguration } from "@mattrax/enterprise-api";
import {
  buildPolicySummaryQuery,
  derivePolicyDelivery,
  resolvePolicyScopes,
} from "@mattrax/enterprise-api";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";

const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

type DeviceSeed = {
  id: string;
  organizationId: string;
  proto: "apple" | "win" | "android";
  declarationMode?: "ddm" | "legacy";
};

const devices: ReadonlyArray<DeviceSeed> = [
  { id: "d1", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d2", organizationId: "org-1", proto: "apple", declarationMode: "legacy" },
  { id: "d3", organizationId: "org-1", proto: "win" },
  { id: "d4", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d5", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d6", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d7", organizationId: "org-2", proto: "apple", declarationMode: "ddm" },
  { id: "d8", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d9", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d10", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d11", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d12", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d13", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d14", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
  { id: "d15", organizationId: "org-1", proto: "apple", declarationMode: "ddm" },
];

const configurations: ReadonlyArray<PolicySummaryConfiguration> = [
  {
    policyId: "policy-1",
    kind: "mttx.apple.declaration.k1",
    hash: "h1",
    hasVariables: false,
    legacy: false,
  },
  {
    policyId: "policy-1",
    kind: "mttx.apple.custom.k2",
    hash: "h2",
    hasVariables: false,
    legacy: true,
  },
  {
    policyId: "policy-1",
    kind: "mttx.apple.declaration.k3",
    hash: "h3",
    hasVariables: false,
    legacy: false,
  },
  {
    policyId: "policy-1",
    kind: "mttx.apple.declaration.k4",
    hash: "h4",
    hasVariables: true,
    legacy: false,
  },
];

const declaration = (
  deviceId: string,
  policyId: string,
  kind: string,
  options: { valid?: string; active?: boolean; token?: string | null } = {},
) => ({
  deviceId,
  identifier: `${policyId}:${kind}`,
  valid: options.valid ?? "valid",
  active: options.active ?? true,
  serverToken: options.token ?? null,
});

const p1 = "policy-1";
const k1 = "mttx.apple.declaration.k1";
const k2 = "mttx.apple.custom.k2";
const k3 = "mttx.apple.declaration.k3";
const k4 = "mttx.apple.declaration.k4";

const declarations = [
  declaration("d1", p1, k1, { token: "h1" }),
  declaration("d1", p1, k2),
  declaration("d1", p1, k3, { token: "h3" }),
  declaration("d1", p1, k4, { token: "resolved" }),
  declaration("d8", p1, k1, { token: "h1" }),
  declaration("d8", p1, k2),
  declaration("d8", p1, k3, { token: "h3" }),
  declaration("d8", p1, k4, { token: "resolved" }),
  declaration("d9", p1, k1, { valid: "invalid", token: "h1" }),
  declaration("d9", p1, k2),
  declaration("d9", p1, k3, { token: "stale" }),
  declaration("d9", p1, k4, { token: "resolved" }),
  // d10 owns all but k1; another policy provides k1, so it is pending.
  declaration("d10", "policy-2", k1, { token: "h1" }),
  declaration("d10", p1, k2),
  declaration("d10", p1, k3, { token: "h3" }),
  declaration("d10", p1, k4, { token: "resolved" }),
  // d11 has no own kinds: every one is provided by another policy.
  declaration("d11", "policy-2", k1, { token: "h1" }),
  declaration("d11", "policy-2", k2),
  declaration("d11", "policy-2", k3, { token: "h3" }),
  declaration("d11", "policy-2", k4, { token: "resolved" }),
  declaration("d13", p1, k1, { token: "h1" }),
  declaration("d13", p1, k2),
  declaration("d13", p1, k3, { token: "h3" }),
  declaration("d13", p1, k4, { token: "resolved" }),
  // MySQL collations are often case-insensitive; the BINARY comparison must
  // treat this uppercase kind as a different declaration, leaving d14 pending.
  declaration("d14", p1, "MTTX.APPLE.DECLARATION.K1", { token: "h1" }),
  // A stale failure is ignored rather than counted as failed.
  declaration("d15", p1, k1, { valid: "invalid", token: "stale" }),
  declaration("d15", p1, k2),
  declaration("d15", p1, k3, { token: "h3" }),
  declaration("d15", p1, k4, { token: "resolved" }),
];

const createTables = async (fixture: MysqlFixture) => {
  const statements = [
    `CREATE TABLE \`user\` (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL, disabled boolean NOT NULL DEFAULT false)`,
    `CREATE TABLE device (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL, proto varchar(16) NOT NULL)`,
    `CREATE TABLE device_apple (device_id varchar(255) PRIMARY KEY, declaration_mode varchar(16))`,
    `CREATE TABLE enterprise_group (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL)`,
    `CREATE TABLE group_device (group_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, PRIMARY KEY (group_id, device_id))`,
    `CREATE TABLE group_exclusion (group_id varchar(255) NOT NULL, target varchar(16) NOT NULL, target_id varchar(255) NOT NULL, PRIMARY KEY (group_id, target, target_id))`,
    `CREATE TABLE group_policy (group_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (group_id, policy_id))`,
    `CREATE TABLE device_policy (device_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (device_id, policy_id))`,
    `CREATE TABLE user_group (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL)`,
    `CREATE TABLE user_group_member (group_id varchar(255) NOT NULL, user_id varchar(255) NOT NULL, PRIMARY KEY (group_id, user_id))`,
    `CREATE TABLE user_group_policy (organization_id varchar(255) NOT NULL, group_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (group_id, policy_id))`,
    `CREATE TABLE user_policy (organization_id varchar(255) NOT NULL, user_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (user_id, policy_id))`,
    `CREATE TABLE device_user (organization_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, user_id varchar(255) NOT NULL, PRIMARY KEY (device_id, user_id))`,
    `CREATE TABLE device_declaration (device_id varchar(255) NOT NULL, identifier varchar(512) NOT NULL, valid varchar(32) NOT NULL, active boolean NOT NULL DEFAULT false, server_token text, PRIMARY KEY (device_id, identifier))`,
  ];

  for (const statement of statements) await fixture.query(statement);
};

const seed = async (fixture: MysqlFixture) => {
  for (const device of devices)
    await fixture.query("INSERT INTO device (id, organization_id, proto) VALUES (?, ?, ?)", [
      device.id,
      device.organizationId,
      device.proto,
    ]);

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
  ] as const)
    await fixture.query("INSERT INTO user (id, organization_id, disabled) VALUES (?, 'org-1', ?)", [
      id,
      disabled,
    ]);

  for (const [id, organizationId] of [
    ["g1", "org-1"],
    ["g2", "org-1"],
    ["g3", "org-1"],
  ] as const)
    await fixture.query("INSERT INTO enterprise_group (id, organization_id) VALUES (?, ?)", [
      id,
      organizationId,
    ]);

  for (const [groupId, deviceId] of [
    ["g1", "d2"],
    ["g1", "d3"],
    ["g1", "d4"],
    ["g1", "d6"],
    ["g2", "d5"],
    ["g3", "d1"],
    ["g3", "d2"],
  ] as const)
    await fixture.query("INSERT INTO group_device (group_id, device_id) VALUES (?, ?)", [
      groupId,
      deviceId,
    ]);

  await fixture.query(
    "INSERT INTO group_exclusion (group_id, target, target_id) VALUES ('g1', 'device', 'd4')",
  );

  for (const [groupId, policyId, mode] of [
    ["g1", p1, "include"],
    ["g2", p1, "exclude"],
    ["g3", "policy-2", "include"],
  ] as const)
    await fixture.query("INSERT INTO group_policy (group_id, policy_id, mode) VALUES (?, ?, ?)", [
      groupId,
      policyId,
      mode,
    ]);

  for (const [deviceId, policyId, mode] of [
    ["d1", p1, "include"],
    ["d6", p1, "exclude"],
    ["d8", p1, "include"],
    ["d9", p1, "include"],
    ["d10", p1, "include"],
    ["d11", p1, "include"],
    ["d12", p1, "include"],
    ["d13", p1, "include"],
    ["d14", p1, "include"],
    ["d15", p1, "include"],
  ] as const)
    await fixture.query("INSERT INTO device_policy (device_id, policy_id, mode) VALUES (?, ?, ?)", [
      deviceId,
      policyId,
      mode,
    ]);

  for (const [groupId, userId] of [
    ["ug1", "u1"],
    ["ug1", "u2"],
    ["ug1", "u3"],
  ] as const)
    await fixture.query("INSERT INTO user_group_member (group_id, user_id) VALUES (?, ?)", [
      groupId,
      userId,
    ]);

  await fixture.query(
    "INSERT INTO user_group_policy (organization_id, group_id, policy_id, mode) VALUES ('org-1', 'ug1', ?, 'include')",
    [p1],
  );
  await fixture.query(
    "INSERT INTO user_policy (organization_id, user_id, policy_id, mode) VALUES ('org-1', 'u2', ?, 'include')",
    [p1],
  );
  await fixture.query(
    "INSERT INTO device_user (organization_id, device_id, user_id) VALUES ('org-1', 'd5', 'u1'), ('org-1', 'd7', 'u3')",
  );

  for (const row of declarations)
    await fixture.query(
      "INSERT INTO device_declaration (device_id, identifier, valid, active, server_token) VALUES (?, ?, ?, ?, ?)",
      [row.deviceId, row.identifier, row.valid, row.active, row.serverToken],
    );
};

const compile = () => {
  const query = buildPolicySummaryQuery({
    organizationId: "org-1",
    policyIds: [p1, "policy-2"],
    configurations,
  });

  return new MySqlDialect().sqlToQuery(query);
};

describe.skipIf(!enabled)("policy summary aggregate on MySQL", () => {
  let fixture: MysqlFixture | undefined;

  beforeAll(async () => {
    fixture = await startMysqlFixture();
    if (!fixture) return;

    await createTables(fixture);
    await seed(fixture);
  }, 60_000);

  afterAll(async () => {
    await fixture?.dispose();
  });

  it("matches resolvePolicyScopes and derivePolicyDelivery for the seeded edge cases", async () => {
    if (!fixture) throw new Error("MySQL fixture unavailable");

    const compiled = compile();
    const rows = await fixture.query(compiled.sql, compiled.params);
    // The production driver executes through prepared statements. Run the same
    // compiled query again over the binary protocol so placeholders, types and
    // aliases are exercised the way the service will see them.
    const prepared = await fixture.execute(compiled.sql, compiled.params);

    expect(prepared.map((row) => String(row.policyId))).toEqual(
      rows.map((row) => String(row.policyId)),
    );

    const byPolicy = new Map(rows.map((row) => [String(row.policyId), row]));

    const scope = resolvePolicyScopes({
      policyIds: [p1, "policy-2"],
      devices: devices.flatMap((device) =>
        device.organizationId === "org-1" ? [{ id: device.id }] : [],
      ),
      groupAssignments: [
        { policyId: p1, groupId: "g1", mode: "include" },
        { policyId: p1, groupId: "g2", mode: "exclude" },
        { policyId: "policy-2", groupId: "g3", mode: "include" },
      ],
      groupMembers: [
        { groupId: "g1", deviceId: "d2" },
        { groupId: "g1", deviceId: "d3" },
        // d4 is removed by the group exclusion; d6 remains a member.
        { groupId: "g1", deviceId: "d6" },
        { groupId: "g2", deviceId: "d5" },
        { groupId: "g3", deviceId: "d1" },
        { groupId: "g3", deviceId: "d2" },
      ],
      deviceAssignments: [
        { policyId: p1, deviceId: "d1", mode: "include" },
        { policyId: p1, deviceId: "d6", mode: "exclude" },
        ...["d8", "d9", "d10", "d11", "d12", "d13", "d14", "d15"].map((deviceId) => ({
          policyId: p1,
          deviceId,
          mode: "include",
        })),
      ],
      userAssignments: [{ policyId: p1, userId: "u2", mode: "include" }],
      userGroupAssignments: [{ policyId: p1, groupId: "ug1", mode: "include" }],
      userGroupMembers: [
        { groupId: "ug1", userId: "u1" },
        { groupId: "ug1", userId: "u2" },
        { groupId: "ug1", userId: "u3" },
      ],
      deviceUsers: [
        { deviceId: "d5", userId: "u1" },
        { deviceId: "d7", userId: "u3" },
      ],
      activeUserIds: new Set(["u1", "u3"]),
    });

    for (const policyId of [p1, "policy-2"]) {
      const expectedScope = scope.get(policyId)!;
      const scopedDevices = devices.filter(
        (device) => device.organizationId === "org-1" && expectedScope.deviceIds.has(device.id),
      );
      const policyConfigurations = configurations.filter((row) => row.policyId === policyId);
      const expectedDelivery = derivePolicyDelivery({
        policyId,
        version: 1,
        configurations: policyConfigurations,
        devices: scopedDevices.map((device) => ({
          id: device.id,
          proto: device.proto,
          declarationMode: device.declarationMode,
        })),
        declarations: declarations.flatMap((row) =>
          expectedScope.deviceIds.has(row.deviceId) ? [row] : [],
        ),
      });
      const row = byPolicy.get(policyId);

      if (!row) throw new Error(`Missing aggregate row for ${policyId}`);

      expect({
        scopedDevices: Number(row.scopedDevices),
        scopedUsers: Number(row.scopedUsers),
        trackedDevices: Number(row.trackedDevices),
        legacyDevices: Number(row.legacyDevices),
        deliveredDevices: Number(row.deliveredDevices),
        failedDevices: Number(row.failedDevices),
        overriddenDevices: Number(row.overriddenDevices),
        pendingDevices: Number(row.pendingDevices),
      }).toEqual({
        scopedDevices: expectedDelivery.scopedDevices,
        scopedUsers: expectedScope.userIds.size,
        trackedDevices: expectedDelivery.trackedDevices,
        legacyDevices: expectedDelivery.legacyDevices,
        deliveredDevices: expectedDelivery.deliveredDevices,
        failedDevices: expectedDelivery.failedDevices,
        overriddenDevices: expectedDelivery.overriddenDevices,
        pendingDevices: expectedDelivery.pendingDevices,
      });
    }
  });
});
