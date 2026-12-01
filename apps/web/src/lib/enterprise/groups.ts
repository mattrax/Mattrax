import { DeviceId, GroupId, PolicyId, UserId } from "@mattrax/crypto";
import type { RouteParam } from "./transport";
import { required, endpoint } from "./transport";
import type {
  DynamicGroupKind,
  DynamicGroupRules,
  SaveGroupRequest,
} from "@mattrax/enterprise-domain/client";

type PolicyRef = string | { id: string; mode?: "include" | "exclude" };

const policyRef = (value: PolicyRef): PolicyId | { id: PolicyId; mode?: "include" | "exclude" } =>
  typeof value === "string"
    ? PolicyId.fromParam(value)
    : { ...value, id: PolicyId.fromParam(value.id) };

const membershipTargets = (
  targets:
    | {
        devices?: string[];
        policies?: PolicyRef[];
        childGroups?: string[];
      }
    | undefined,
) =>
  targets && {
    ...targets,
    devices: targets.devices?.map((id) => DeviceId.fromParam(id)),
    policies: targets.policies?.map(policyRef),
    childGroups: targets.childGroups?.map((id) => GroupId.fromParam(id)),
  };

const exclusionTargets = (targets: { devices?: string[]; users?: string[] } | undefined) =>
  targets && {
    devices: targets.devices?.map((id) => DeviceId.fromParam(id)),
    users: targets.users?.map((id) => UserId.fromParam(id)),
  };

/** Device groups and their membership. */
export const createGroupsClient = () => ({
  previewGroup: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.previewGroup({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: GroupId.fromParam(required(id, "id")),
        },
      }),
    ),
  createGroup: (
    tenantId: RouteParam,
    payload: {
      name: string;
      notes?: string | null;
      kind?: DynamicGroupKind;
      rules?: DynamicGroupRules | null;
      directoryGroupId?: string | null;
      devices?: string[];
      policies?: string[];
    },
  ) =>
    endpoint((api) =>
      api.createGroup({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: {
          ...payload,
          directoryGroupId:
            payload.directoryGroupId == null
              ? payload.directoryGroupId
              : GroupId.fromParam(payload.directoryGroupId),
          devices: payload.devices?.map((id) => DeviceId.fromParam(id)),
          policies: payload.policies?.map((id) => PolicyId.fromParam(id)),
        },
      }),
    ),
  /** Header and membership are saved in one request and one transaction. */
  saveGroup: (
    tenantId: RouteParam,
    id: RouteParam,
    {
      directoryGroupId,
      membership,
      ...header
    }: Omit<SaveGroupRequest, "directoryGroupId" | "membership"> & {
      directoryGroupId?: string | null;
      membership?: {
        assign?: {
          devices?: string[];
          policies?: Array<string | { id: string; mode?: "include" | "exclude" }>;
          childGroups?: string[];
        };
        unassign?: {
          devices?: string[];
          policies?: Array<string | { id: string; mode?: "include" | "exclude" }>;
          childGroups?: string[];
        };
        exclude?: { devices?: string[]; users?: string[] };
        unexclude?: { devices?: string[]; users?: string[] };
      };
    },
  ) =>
    endpoint((api) =>
      api.saveGroup({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: GroupId.fromParam(required(id, "id")),
        },
        payload: {
          ...header,
          ...(directoryGroupId === undefined
            ? {}
            : {
                directoryGroupId:
                  directoryGroupId === null ? null : GroupId.fromParam(directoryGroupId),
              }),
          ...(membership === undefined
            ? {}
            : {
                membership: {
                  assign: membershipTargets(membership.assign),
                  unassign: membershipTargets(membership.unassign),
                  exclude: exclusionTargets(membership.exclude),
                  unexclude: exclusionTargets(membership.unexclude),
                },
              }),
        },
      }),
    ),
  deleteGroups: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deleteGroups({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
  duplicateGroup: (tenantId: RouteParam, id: RouteParam, name?: string) =>
    endpoint((api) =>
      api.duplicateGroup({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: GroupId.fromParam(required(id, "id")),
        },
        payload: { name },
      }),
    ),
  syncGroups: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.syncGroups({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
});
