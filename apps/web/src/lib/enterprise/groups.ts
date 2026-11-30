import type { RouteParam } from "./transport";
import { required, endpoint } from "./transport";
import { GroupRow } from "@mattrax/enterprise-domain/client";
import type { DynamicGroupKind, DynamicGroupRules } from "@mattrax/enterprise-domain/client";

/** Device groups and their membership. */
export const createGroupsClient = () => ({
  previewGroup: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.previewGroup({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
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
      api.createGroup({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  patchGroup: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: Partial<Pick<GroupRow, "name" | "notes" | "kind" | "rules" | "directoryGroupId">> & {
      /** The group's `updatedAt` when the editor loaded it; 412 on a mismatch. */
      expectedUpdatedAt?: string;
    },
  ) =>
    endpoint((api) =>
      api.patchGroup({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  patchGroupMembers: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: {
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
    },
  ) =>
    endpoint((api) =>
      api.patchGroupMembers({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload,
      }),
    ),
  deleteGroups: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.deleteGroups({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
  duplicateGroup: (tenantId: RouteParam, id: RouteParam, name?: string) =>
    endpoint((api) =>
      api.duplicateGroup({
        params: { tenantId: required(tenantId, "tenantId"), id: required(id, "id") },
        payload: { name },
      }),
    ),
  syncGroups: (tenantId: RouteParam, ids: string[]) =>
    endpoint((api) =>
      api.syncGroups({ params: { tenantId: required(tenantId, "tenantId") }, payload: ids }),
    ),
});
