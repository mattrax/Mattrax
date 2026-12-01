import { DeviceId, PatchPolicyId, RestrictedSoftwareId, ScriptId } from "@mattrax/crypto";
import type { RouteParam } from "./transport";
import {
  required,
  migrationEndpoint,
  patchPolicyEndpoint,
  restrictedSoftwareEndpoint,
  scriptEndpoint,
} from "./transport";
import type {
  CreateFleetMigrationRequest,
  IssueFleetMigrationUnenrolRequest,
  CreateScriptRequest,
  PatchScriptRequest,
  PatchScriptAssignmentsRequest,
  RunScriptRequest,
  ScriptSettings,
  CreateRestrictedSoftwareRequest,
  PatchRestrictedSoftwareRequest,
  PatchRestrictedSoftwareAssignmentsRequest,
  CreatePatchPolicyRequest,
  PatchPatchPolicyRequest,
  QueuePatchPolicyUpdatesRequest,
} from "@mattrax/enterprise-domain/client";

/** Scripts, restricted software and fleet migrations. */
export const createSoftwareClient = () => ({
  listRestrictedSoftware: (tenantId: RouteParam) =>
    restrictedSoftwareEndpoint((api) =>
      api.listRestrictedSoftware({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getRestrictedSoftware: (tenantId: RouteParam, id: RouteParam) =>
    restrictedSoftwareEndpoint((api) =>
      api.getRestrictedSoftware({
        params: { tenantId: required(tenantId, "tenantId"), id: RestrictedSoftwareId.fromParam(required(id, "id")) },
      }),
    ),
  createRestrictedSoftware: (tenantId: RouteParam, payload: CreateRestrictedSoftwareRequest) =>
    restrictedSoftwareEndpoint(
      (api) =>
        api.createRestrictedSoftware({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "restricted-software-change" },
    ),
  patchRestrictedSoftware: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchRestrictedSoftwareRequest,
  ) =>
    restrictedSoftwareEndpoint(
      (api) =>
        api.patchRestrictedSoftware({
          params: { tenantId: required(tenantId, "tenantId"), id: RestrictedSoftwareId.fromParam(required(id, "id")) },
          payload,
        }),
      { stepUp: "restricted-software-change" },
    ),
  deleteRestrictedSoftware: (tenantId: RouteParam, id: RouteParam) =>
    restrictedSoftwareEndpoint(
      (api) =>
        api.deleteRestrictedSoftware({
          params: { tenantId: required(tenantId, "tenantId"), id: RestrictedSoftwareId.fromParam(required(id, "id")) },
        }),
      { stepUp: "restricted-software-change" },
    ),
  patchRestrictedSoftwareAssignments: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchRestrictedSoftwareAssignmentsRequest,
  ) =>
    restrictedSoftwareEndpoint(
      (api) =>
        api.patchRestrictedSoftwareAssignments({
          params: { tenantId: required(tenantId, "tenantId"), id: RestrictedSoftwareId.fromParam(required(id, "id")) },
          payload,
        }),
      { stepUp: "restricted-software-change" },
    ),
  listRestrictedSoftwareViolations: (
    tenantId: RouteParam,
    query: {
      status?: "open" | "resolved";
      platform?: "apple" | "win" | "android";
      ruleId?: string;
      limit?: number;
    } = {},
  ) =>
    restrictedSoftwareEndpoint((api) =>
      api.listRestrictedSoftwareViolations({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  getDeviceRestrictedSoftware: (tenantId: RouteParam, id: RouteParam) =>
    restrictedSoftwareEndpoint((api) =>
      api.getDeviceRestrictedSoftware({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
        },
      }),
    ),
  listPatchPolicies: (tenantId: RouteParam) =>
    patchPolicyEndpoint((api) =>
      api.listPatchPolicies({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getPatchPolicy: (tenantId: RouteParam, id: RouteParam) =>
    patchPolicyEndpoint((api) =>
      api.getPatchPolicy({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: PatchPolicyId.fromParam(required(id, "id")),
        },
      }),
    ),
  createPatchPolicy: (tenantId: RouteParam, payload: CreatePatchPolicyRequest) =>
    patchPolicyEndpoint(
      (api) =>
        api.createPatchPolicy({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "patch-policy-change" },
    ),
  patchPatchPolicy: (tenantId: RouteParam, id: RouteParam, payload: PatchPatchPolicyRequest) =>
    patchPolicyEndpoint(
      (api) =>
        api.patchPatchPolicy({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: PatchPolicyId.fromParam(required(id, "id")),
          },
          payload,
        }),
      { stepUp: "patch-policy-change" },
    ),
  deletePatchPolicy: (tenantId: RouteParam, id: RouteParam) =>
    patchPolicyEndpoint(
      (api) =>
        api.deletePatchPolicy({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: PatchPolicyId.fromParam(required(id, "id")),
          },
        }),
      { stepUp: "patch-policy-change" },
    ),
  queuePatchPolicyUpdates: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: QueuePatchPolicyUpdatesRequest = {},
  ) =>
    patchPolicyEndpoint(
      (api) =>
        api.queuePatchPolicyUpdates({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: PatchPolicyId.fromParam(required(id, "id")),
          },
          payload,
        }),
      { stepUp: "patch-policy-change" },
    ),
  getDevicePatchStatus: (tenantId: RouteParam, id: RouteParam) =>
    patchPolicyEndpoint((api) =>
      api.getDevicePatchStatus({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
        },
      }),
    ),
  listScripts: (tenantId: RouteParam) =>
    scriptEndpoint((api) =>
      api.listScripts({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getScript: (tenantId: RouteParam, id: RouteParam) =>
    scriptEndpoint((api) =>
      api.getScript({
        params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
      }),
    ),
  /**
   * Creating a script is additive, so it does not need a step-up. Editing,
   * assigning, renaming or deleting an existing script still does.
   */
  createScript: (tenantId: RouteParam, payload: CreateScriptRequest) =>
    scriptEndpoint((api) =>
      api.createScript({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  patchScript: (tenantId: RouteParam, id: RouteParam, payload: PatchScriptRequest) =>
    scriptEndpoint(
      (api) =>
        api.patchScript({
          params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
          payload,
        }),
      { stepUp: "script-change" },
    ),
  deleteScript: (tenantId: RouteParam, id: RouteParam) =>
    scriptEndpoint(
      (api) =>
        api.deleteScript({
          params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
        }),
      { stepUp: "script-change" },
    ),
  getScriptAssignments: (tenantId: RouteParam, id: RouteParam) =>
    scriptEndpoint((api) =>
      api.getScriptAssignments({
        params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
      }),
    ),
  patchScriptAssignments: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchScriptAssignmentsRequest,
  ) =>
    scriptEndpoint(
      (api) =>
        api.patchScriptAssignments({
          params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
          payload,
        }),
      { stepUp: "script-change" },
    ),
  runScript: (tenantId: RouteParam, id: RouteParam, payload: RunScriptRequest = {}) =>
    scriptEndpoint(
      (api) =>
        api.runScript({
          params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
          payload,
        }),
      { stepUp: "script-run" },
    ),
  listScriptExecutions: (tenantId: RouteParam, id: RouteParam, deviceId?: string) =>
    scriptEndpoint((api) =>
      api.listScriptExecutions({
        params: { tenantId: required(tenantId, "tenantId"), id: ScriptId.fromParam(required(id, "id")) },
        query: { deviceId, limit: 100 },
      }),
    ),
  patchScriptSettings: (tenantId: RouteParam, payload: ScriptSettings) =>
    scriptEndpoint(
      (api) =>
        api.patchScriptSettings({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "script-change" },
    ),
  listFleetMigrations: (tenantId: RouteParam) =>
    migrationEndpoint((api) =>
      api.listFleetMigrations({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getFleetMigration: (tenantId: RouteParam, migrationId: RouteParam) =>
    migrationEndpoint((api) =>
      api.getFleetMigration({
        params: {
          tenantId: required(tenantId, "tenantId"),
          migrationId: required(migrationId, "migrationId"),
        },
      }),
    ),
  createFleetMigration: (tenantId: RouteParam, payload: CreateFleetMigrationRequest) =>
    migrationEndpoint((api) =>
      api.createFleetMigration({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  deleteFleetMigration: (tenantId: RouteParam, migrationId: RouteParam) =>
    migrationEndpoint((api) =>
      api.deleteFleetMigration({
        params: {
          tenantId: required(tenantId, "tenantId"),
          migrationId: required(migrationId, "migrationId"),
        },
      }),
    ),
  issueFleetMigrationUnenrol: (
    tenantId: RouteParam,
    migrationId: RouteParam,
    payload: IssueFleetMigrationUnenrolRequest,
  ) =>
    migrationEndpoint(
      (api) =>
        api.issueFleetMigrationUnenrol({
          params: {
            tenantId: required(tenantId, "tenantId"),
            migrationId: required(migrationId, "migrationId"),
          },
          payload,
        }),
      { stepUp: "device-command" },
    ),
  markFleetMigrationUnenrolled: (
    tenantId: RouteParam,
    migrationId: RouteParam,
    entryId: RouteParam,
  ) =>
    migrationEndpoint((api) =>
      api.markFleetMigrationUnenrolled({
        params: {
          tenantId: required(tenantId, "tenantId"),
          migrationId: required(migrationId, "migrationId"),
          entryId: required(entryId, "entryId"),
        },
      }),
    ),
  confirmFleetMigrationEntry: (
    tenantId: RouteParam,
    migrationId: RouteParam,
    entryId: RouteParam,
  ) =>
    migrationEndpoint((api) =>
      api.confirmFleetMigrationEntry({
        params: {
          tenantId: required(tenantId, "tenantId"),
          migrationId: required(migrationId, "migrationId"),
          entryId: required(entryId, "entryId"),
        },
      }),
    ),
});
