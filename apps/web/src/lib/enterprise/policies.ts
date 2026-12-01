import type { RouteParam } from "./transport";
import { required, endpoint, attributeEndpoint } from "./transport";
import { DeploymentId, DeviceId, GroupId, PolicyId, UserId } from "@mattrax/crypto";
import { PolicyRow } from "@mattrax/enterprise-domain/client";

type AssignmentRef = string | { id: string; mode?: "include" | "exclude" };

const assignmentRef = <T>(value: AssignmentRef, brand: (id: string) => T) =>
  typeof value === "string" ? brand(value) : { ...value, id: brand(value.id) };

/** Policies, assignments, deployments and mobileconfig helpers. */
export const createPoliciesClient = () => ({
  createPolicy: (
    tenantId: RouteParam,
    payload: {
      name: string;
      notes?: string | null;
      priority?: number;
      enabled?: boolean;
      /** Import writes the policy and its settings together. */
      configurations?: PolicyRow["configurations"];
      configurationScopes?: PolicyRow["configurationScopes"];
    },
  ) =>
    endpoint((api) =>
      api.createPolicy({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  patchPolicy: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: Partial<
      Pick<
        PolicyRow,
        "name" | "notes" | "configurations" | "configurationScopes" | "priority" | "enabled"
      >
    > & {
      /** The policy's `updatedAt` when the editor loaded it; 412 on a mismatch. */
      expectedUpdatedAt?: string;
    },
  ) =>
    endpoint((api) =>
      api.patchPolicy({
        params: { tenantId: required(tenantId, "tenantId"), id: PolicyId.fromParam(required(id, "id")) },
        payload,
      }),
    ),
  uploadPolicyApplication: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: { fileName: string; contentType?: string; content: string },
  ) =>
    endpoint((api) =>
      api.uploadPolicyApplication({
        params: { tenantId: required(tenantId, "tenantId"), id: PolicyId.fromParam(required(id, "id")) },
        payload,
      }),
    ),
  downloadPolicyApplication: (tenantId: RouteParam, id: RouteParam, sha256: string) =>
    endpoint((api) =>
      api.downloadPolicyApplication({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: PolicyId.fromParam(required(id, "id")),
          sha256: required(sha256, "sha256"),
        },
      }),
    ),
  getPolicyAssignments: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getPolicyAssignments({
        params: { tenantId: required(tenantId, "tenantId"), id: PolicyId.fromParam(required(id, "id")) },
      }),
    ),
  patchPolicyAssignments: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: {
      assign?: Array<string | { id: string; mode?: "include" | "exclude" }>;
      unassign?: Array<string | { id: string; mode?: "include" | "exclude" }>;
      assignUsers?: Array<string | { id: string; mode?: "include" | "exclude" }>;
      unassignUsers?: Array<string | { id: string; mode?: "include" | "exclude" }>;
      assignUserGroups?: Array<string | { id: string; mode?: "include" | "exclude" }>;
      unassignUserGroups?: Array<string | { id: string; mode?: "include" | "exclude" }>;
    },
  ) =>
    endpoint((api) =>
      api.patchPolicyAssignments({
        params: { tenantId: required(tenantId, "tenantId"), id: PolicyId.fromParam(required(id, "id")) },
        payload: {
          assign: payload.assign?.map((ref) => assignmentRef(ref, DeviceId.fromParam)),
          unassign: payload.unassign?.map((ref) => assignmentRef(ref, DeviceId.fromParam)),
          assignUsers: payload.assignUsers?.map((ref) => assignmentRef(ref, UserId.fromParam)),
          unassignUsers: payload.unassignUsers?.map((ref) =>
            assignmentRef(ref, UserId.fromParam),
          ),
          assignUserGroups: payload.assignUserGroups?.map((ref) =>
            assignmentRef(ref, GroupId.fromParam),
          ),
          unassignUserGroups: payload.unassignUserGroups?.map((ref) =>
            assignmentRef(ref, GroupId.fromParam),
          ),
        },
      }),
    ),
  deletePolicies: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deletePolicies({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
  duplicatePolicy: (tenantId: RouteParam, id: RouteParam, name?: string) =>
    endpoint((api) =>
      api.duplicatePolicy({
        params: { tenantId: required(tenantId, "tenantId"), id: PolicyId.fromParam(required(id, "id")) },
        payload: { name },
      }),
    ),
  listPolicyDeployments: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.listPolicyDeployments({
        params: { tenantId: required(tenantId, "tenantId"), id: PolicyId.fromParam(required(id, "id")) },
      }),
    ),
  /** Per-device progress for one version; pass "latest" to follow new saves. */
  getPolicyDeploymentDevices: (
    tenantId: RouteParam,
    id: RouteParam,
    version: string | number,
    options: { limit?: number; offset?: number } = {},
  ) =>
    attributeEndpoint((api) =>
      api.getPolicyDeploymentDevices({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: PolicyId.fromParam(required(id, "id")),
          version: String(version),
        },
        query: { limit: options.limit ?? 50, offset: options.offset ?? 0 },
      }),
    ),
  rollbackPolicy: (tenantId: RouteParam, id: RouteParam, deploymentId: string) =>
    endpoint((api) =>
      api.rollbackPolicy({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: PolicyId.fromParam(required(id, "id")),
          deploymentId: DeploymentId.fromParam(deploymentId),
        },
      }),
    ),
  syncPolicies: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.syncPolicies({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
  previewMobileconfig: (mobileconfig: string) =>
    attributeEndpoint((api) => api.previewMobileconfig({ payload: { mobileconfig } })),
  extractMobileconfig: (mobileconfig: string) =>
    attributeEndpoint((api) => api.extractMobileconfig({ payload: { mobileconfig } })),
});
