import { Effect, Layer, Schema } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { HttpApi, HttpApiBuilder, HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import { describe, expect, it } from "vitest";
import {
  AccountId,
  DeviceId,
  EnrollmentId,
  ExecutionId,
  GroupId,
  PolicyId,
  PreRegistrationId,
  WidgetId,
  RoleId,
  ScriptId,
  TenantId,
  UserId,
} from "@mattrax/crypto";
import {
  DashboardLayoutRequest,
  DevicePreRegistrationListResponse,
  EffectivePolicyResponse,
  EnrollmentAttemptsResponse,
  MeResponse,
  PolicyAssignmentsResponse,
  ScriptAgentSyncResponse,
  TenantEnrollmentInfo,
} from "@mattrax/enterprise-domain";
import { makeHttpHandler } from "./helpers.js";

/**
 * The ID refactor is a compile-time nominal-typing change. Wire schemas must
 * keep encoding/decoding legacy ids that predate the factory prefixes. This
 * response deliberately contains every shape that used to be template-literal
 * validated: account/tenant shell, policy assignments, enrollment and
 * pre-registration rows.
 */
const WireResponse = Schema.Struct({
  me: MeResponse,
  assignments: PolicyAssignmentsResponse,
  enrollment: TenantEnrollmentInfo,
  enrollmentAttempts: EnrollmentAttemptsResponse,
  effectivePolicy: EffectivePolicyResponse,
  scriptAgent: ScriptAgentSyncResponse,
  preRegistrations: DevicePreRegistrationListResponse,
});

const legacyAccountId: AccountId = AccountId.fromParam("account-1");
const legacyTenantId: TenantId = TenantId.fromParam("0123456789abcdef01234567");
const legacyDeviceId: DeviceId = DeviceId.fromParam("device-1");
const legacyGroupId: GroupId = GroupId.fromParam("group-1");
const legacyUserId: UserId = UserId.fromParam("user-1");
const legacyEnrollmentId: EnrollmentId = EnrollmentId.fromParam("enrollment-1");
const legacyExecutionId: ExecutionId = ExecutionId.fromParam("execution-1");
const legacyScriptId: ScriptId = ScriptId.fromParam("script-1");
const legacyPreRegistrationId: PreRegistrationId =
  PreRegistrationId.fromParam("pre-registration-1");
const legacyRoleId: RoleId = RoleId.fromParam("role-1");
const legacyPolicyId: PolicyId = PolicyId.fromParam("policy-1");
const legacyWidgetId: WidgetId = WidgetId.fromParam("widget-1");

const response = {
  me: {
    account: {
      id: legacyAccountId,
      name: "Owner",
      email: "owner@example.com",
      emailVerified: true,
      mfaEnabled: false,
      totpEnabled: false,
      passkeyEnabled: true,
      mfaRequired: false,
      defaultTenantId: legacyTenantId,
    },
    tenants: [
      {
        id: legacyTenantId,
        name: "Legacy tenant",
        slug: "legacy",
        role: "owner",
        roleId: legacyRoleId,
        roleName: "Owner",
        roleKind: "built-in" as const,
        permissions: [],
      },
    ],
  },
  assignments: {
    groups: [
      { id: legacyGroupId, name: "Staff", mode: "include" as const, priority: 0 },
    ],
    devices: [
      { id: legacyDeviceId, name: "Mac", mode: "include" as const, priority: 0 },
    ],
    users: [
      {
        id: legacyUserId,
        name: "Ada",
        email: "ada@example.com",
        mode: "include" as const,
        priority: 0,
      },
    ],
    userGroups: [
      {
        id: legacyGroupId,
        name: "Engineering",
        mode: "include" as const,
        priority: 0,
        memberCount: 1,
      },
    ],
  },
  enrollment: {
    id: legacyEnrollmentId,
    code: null,
    enrollmentAccess: "open" as const,
    directoryEnrollmentEnabled: true,
    directoryProviderConfigured: false,
    enabledApple: true,
    enabledWindows: true,
    enabledAndroid: false,
    enabledAssetTag: false,
    maxDevices: 100,
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  },
  enrollmentAttempts: {
    attempts: [
      {
        id: "attempt-1",
        enrollmentId: legacyEnrollmentId,
        platform: "apple" as const,
        outcome: "ok" as const,
        createdAt: "2026-01-01T00:00:00.000Z",
      },
    ],
  },
  effectivePolicy: {
    deviceId: legacyDeviceId,
    configurations: [
      {
        kind: "mttx.apple.device",
        policyId: legacyPolicyId,
        policyName: "Legacy policy",
        priority: 0,
        scope: "group" as const,
        groupIds: [legacyGroupId],
        groupNames: ["Staff"],
        userIds: [legacyUserId],
        userNames: ["Ada"],
        userGroupIds: [legacyGroupId],
        userGroupNames: ["Engineering"],
        hash: "hash",
      },
    ],
    policies: [
      {
        policyId: legacyPolicyId,
        policyName: "Legacy policy",
        priority: 0,
        scope: "group" as const,
        groupIds: [legacyGroupId],
        groupNames: ["Staff"],
        userIds: [legacyUserId],
        userNames: ["Ada"],
        userGroupIds: [legacyGroupId],
        userGroupNames: ["Engineering"],
        kinds: ["mttx.apple.device"],
      },
    ],
    overridden: [],
    exclusions: [
      {
        policyId: legacyPolicyId,
        policyName: "Legacy policy",
        scope: "group" as const,
        groupId: legacyGroupId,
        groupName: "Staff",
        userIds: [legacyUserId],
        userNames: ["Ada"],
        userGroupId: legacyGroupId,
        userGroupName: "Engineering",
        kinds: [],
        effective: true,
        reason: "group-exclude" as const,
      },
    ],
  },
  scriptAgent: {
    scripts: [
      {
        id: legacyScriptId,
        name: "Legacy script",
        language: "bash" as const,
        body: "echo hi",
        runAs: "root" as const,
        timeoutSeconds: 30,
        environment: [],
        trigger: { type: "manual" as const },
        digest: "digest",
        runId: legacyExecutionId,
        runExpiresAt: null,
      },
    ],
  },
  preRegistrations: {
    rows: [
      {
        id: legacyPreRegistrationId,
        serial: "C02LEGACY",
        groupId: legacyGroupId,
        consumedDeviceId: null,
        createdAt: "2026-01-01T00:00:00.000Z",
        updatedAt: "2026-01-01T00:00:00.000Z",
      },
    ],
  },
};

const makeHandler = () => {
  const api = HttpApi.make("BrandedWireCompatibility").add(
    HttpApiGroup.make("Wire")
      .add(
        HttpApiEndpoint.get("legacyWire", "/legacy", {
          success: WireResponse,
        }),
      )
      .add(
        HttpApiEndpoint.post("layout", "/layout", {
          payload: DashboardLayoutRequest,
          success: DashboardLayoutRequest,
        }),
      )
      .prefix("/api"),
  );

  const layer = HttpApiBuilder.layer(api).pipe(
    Layer.provide(
      HttpApiBuilder.group(api, "Wire", (handlers) =>
        handlers
          .handle("legacyWire", () => Effect.succeed(response))
          .handle("layout", ({ payload }) => Effect.succeed(payload)),
      ),
    ),
    Layer.provide(HttpRouter.layer),
    Layer.provide(HttpServer.layerServices),
  );

  return makeHttpHandler(layer);
};

describe("branded wire compatibility", () => {
  it("encodes legacy unprefixed ids without failing the response", async () => {
    const result = await makeHandler()(new Request("http://localhost/api/legacy"));

    expect(result.status).toBe(200);
    await expect(result.json()).resolves.toMatchObject({
      me: { account: { defaultTenantId: legacyTenantId } },
      assignments: { groups: [{ id: legacyGroupId }] },
      enrollment: { id: legacyEnrollmentId },
      enrollmentAttempts: { attempts: [{ enrollmentId: legacyEnrollmentId }] },
      effectivePolicy: { exclusions: [{ groupId: legacyGroupId }] },
      scriptAgent: { scripts: [{ runId: legacyExecutionId }] },
      preRegistrations: { rows: [{ id: legacyPreRegistrationId }] },
    });
  });

  it("decodes legacy dashboard layout widget ids over HTTP", async () => {
    const result = await makeHandler()(
      new Request("http://localhost/api/layout", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ widgets: [{ id: legacyWidgetId }] }),
      }),
    );

    expect(result.status).toBe(200);
    const decoded = Schema.decodeUnknownSync(DashboardLayoutRequest)(await result.json());
    expect(decoded.widgets[0]?.id).toBe(legacyWidgetId);
  });

  it("decodes the same body with the client-facing schemas", async () => {
    const result = await makeHandler()(new Request("http://localhost/api/legacy"));
    const decoded = Schema.decodeUnknownSync(WireResponse)(await result.json());

    expect(decoded.me.account.defaultTenantId).toBe(legacyTenantId);
    expect(decoded.assignments.groups[0]?.id).toBe(legacyGroupId);
    expect(decoded.assignments.devices[0]?.id).toBe(legacyDeviceId);
    expect(decoded.assignments.users[0]?.id).toBe(legacyUserId);
    expect(decoded.enrollment.id).toBe(legacyEnrollmentId);
    expect(decoded.enrollmentAttempts.attempts[0]?.enrollmentId).toBe(legacyEnrollmentId);
    expect(decoded.effectivePolicy.exclusions[0]?.groupId).toBe(legacyGroupId);
    expect(decoded.effectivePolicy.policies[0]?.groupIds[0]).toBe(legacyGroupId);
    expect(decoded.scriptAgent.scripts[0]?.runId).toBe(legacyExecutionId);
    expect(decoded.preRegistrations.rows[0]?.id).toBe(legacyPreRegistrationId);
  });
});
