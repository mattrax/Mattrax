import { ViewId } from "@mattrax/crypto";
import type { RouteParam, EnterpriseRequestContext } from "./transport";
import { required, endpoint, listEndpoint } from "./transport";
import { Effect } from "effect";
import type { ApplicationSearchQuery, AddCatalogueTitleRequest, CatalogueSearchQuery, DeviceSearchQuery, DeviceViewQuery, DirectoryGroupSearchQuery, Entity, GroupSearchQuery, LegacyListQuery, PolicySearchQuery, RowFor, UserSearchQuery } from "@mattrax/enterprise-domain/client";
import { COMPLETE_LIST_PAGE } from "./complete-list";

/**
 * Explicit page size for a legacy collection a surface genuinely needs whole.
 * It lives in `complete-list` so the request default and the query-key window
 * share one definition.
 */
export { COMPLETE_LIST_PAGE };

/** Cross-entity search, device views and the software catalogue search. */
export const createSearchClient = () => ({
  list: <E extends Entity>(
    tenantId: RouteParam,
    entity: E,
    _group?: string,
    context: EnterpriseRequestContext = {},
    query: LegacyListQuery = COMPLETE_LIST_PAGE,
  ) =>
    endpoint(
      (api) => {
        const params = { tenantId: required(tenantId, "tenantId") };

        if (entity === "device")
          // SAFETY: the `"device"` branch selects the device endpoint, so its rows
          // are exactly `RowFor<E>` for the caller's entity type parameter.
          return api.listDevices({ params, query }) as Effect.Effect<
            { rows: RowFor<E>[]; total: number },
            Effect.Error<ReturnType<typeof api.listDevices>>,
            never
          >;

        if (entity === "group")
          // SAFETY: the `"group"` branch selects the group endpoint, so its rows
          // are exactly `RowFor<E>` for the caller's entity type parameter.
          return api.listGroups({ params, query }) as Effect.Effect<
            { rows: RowFor<E>[]; total: number },
            Effect.Error<ReturnType<typeof api.listGroups>>,
            never
          >;

        // SAFETY: the remaining branch selects the policy endpoint, so its rows
        // are exactly `RowFor<E>` for the caller's entity type parameter.
        return api.listPolicies({ params, query }) as Effect.Effect<
          { rows: RowFor<E>[]; total: number },
          Effect.Error<ReturnType<typeof api.listPolicies>>,
          never
        >;
      },
      { ...context },
    ),
  /** Tenant-scoped device/group/policy search used by the command palette. */
  search: (tenantId: RouteParam, query: { q?: string; limit?: number } = {}) =>
    endpoint((api) => api.search({ params: { tenantId: required(tenantId, "tenantId") }, query })),
  searchDevices: (
    tenantId: RouteParam,
    query: DeviceSearchQuery = {},
    context: EnterpriseRequestContext = {},
  ) =>
    endpoint(
      (api) => api.searchDevices({ params: { tenantId: required(tenantId, "tenantId") }, query }),
      { ...context },
    ),
  /** Named device-list views visible to the caller, including their default. */
  listDeviceViews: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listDeviceViews({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  createDeviceView: (
    tenantId: RouteParam,
    payload: {
      name: string;
      description?: string | null;
      visibility?: "private" | "tenant";
      query: DeviceViewQuery;
    },
  ) =>
    endpoint((api) =>
      api.createDeviceView({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  patchDeviceView: (
    tenantId: RouteParam,
    viewId: RouteParam,
    payload: {
      name?: string;
      description?: string | null;
      visibility?: "private" | "tenant";
      query?: DeviceViewQuery;
    },
  ) =>
    endpoint((api) =>
      api.patchDeviceView({
        params: {
          tenantId: required(tenantId, "tenantId"),
          viewId: required(viewId, "viewId"),
        },
        payload,
      }),
    ),
  deleteDeviceView: (tenantId: RouteParam, viewId: RouteParam) =>
    endpoint((api) =>
      api.deleteDeviceView({
        params: {
          tenantId: required(tenantId, "tenantId"),
          viewId: required(viewId, "viewId"),
        },
      }),
    ),
  setDefaultDeviceView: (tenantId: RouteParam, viewId: string | null) =>
    endpoint((api) =>
      api.setDefaultDeviceView({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { viewId: viewId ? ViewId.fromParam(viewId) : null },
      }),
    ),
  /** Server-paginated group list for the groups table. */
  searchGroups: (tenantId: RouteParam, query: GroupSearchQuery = {}) =>
    listEndpoint((api) =>
      api.searchGroups({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** Server-paginated policy list for the policies table. */
  searchPolicies: (tenantId: RouteParam, query: PolicySearchQuery = {}) =>
    listEndpoint((api) =>
      api.searchPolicies({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** Server-paginated application catalogue for the applications table. */
  searchApplications: (tenantId: RouteParam, query: ApplicationSearchQuery = {}) =>
    listEndpoint((api) =>
      api.searchApplications({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** Server-paginated directory people for assignment pickers. */
  searchUsers: (tenantId: RouteParam, query: UserSearchQuery = {}) =>
    listEndpoint((api) =>
      api.searchUsers({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** Server-paginated directory (IdP) groups for user-assignment pickers. */
  searchDirectoryGroups: (tenantId: RouteParam, query: DirectoryGroupSearchQuery = {}) =>
    listEndpoint((api) =>
      api.searchDirectoryGroups({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** Server-paginated curated software catalogue. */
  searchSoftwareCatalogue: (tenantId: RouteParam, query: CatalogueSearchQuery = {}) =>
    endpoint((api) =>
      api.searchSoftwareCatalogue({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  getSoftwareCatalogueTitle: (tenantId: RouteParam, titleId: RouteParam) =>
    endpoint((api) =>
      api.getSoftwareCatalogueTitle({
        params: { tenantId: required(tenantId, "tenantId"), titleId: required(titleId, "titleId") },
      }),
    ),
  /** Create one tenant application per selected catalogue deployment method. */
  addSoftwareCatalogueTitle: (
    tenantId: RouteParam,
    titleId: RouteParam,
    payload: AddCatalogueTitleRequest,
  ) =>
    endpoint((api) =>
      api.addSoftwareCatalogueTitle({
        params: { tenantId: required(tenantId, "tenantId"), titleId: required(titleId, "titleId") },
        payload,
      }),
    ),
});
