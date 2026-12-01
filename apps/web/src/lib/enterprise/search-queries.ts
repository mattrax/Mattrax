import type { RouteParam, EnterpriseRequestContext } from "./transport";
import { enterpriseKeys } from "./keys";
import { cacheEntityRows } from "./entity-cache";
import { enterpriseQueryOptions } from "./query-options";
import { infiniteQueryOptions, keepPreviousData } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";
import { DEVICE_SEARCH_MAX_OFFSET } from "@mattrax/enterprise-domain/client";
import type { ApplicationSearchQuery, ApplicationSearchResponse, CatalogueSearchQuery, CatalogueSearchResponse, DeviceSearchQuery, DeviceSearchResponse, DirectoryGroupSearchQuery, DirectoryGroupSearchResponse, Entity, GroupSearchQuery, GroupSearchResponse, LegacyListQuery, PolicySearchQuery, PolicySearchResponse, UserSearchQuery, UserSearchResponse } from "@mattrax/enterprise-domain/client";

import { legacyListWindow } from "./complete-list";
import type { Enterprise } from "./clients";

/** Cross-entity search, device views and the software catalogue search. */
export const createSearchQueries = (api: Enterprise) => {
  return {
  list: <E extends Entity>(
    tenantId: RouteParam,
    entity: E,
    group?: string,
    context: EnterpriseRequestContext = {},
    query?: LegacyListQuery,
  ) =>
    enterpriseQueryOptions({
      queryKey: [...enterpriseKeys.list(tenantId, entity, group), ...legacyListWindow(query)],
      queryFn: () => api.list(tenantId, entity, group, context, query),
      onData: (data, client) => cacheEntityRows(client, tenantId, entity, data.rows),
      enabled: Boolean(tenantId),
    }),
  item: <E extends Entity>(tenantId: RouteParam, entity: E, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.item(tenantId, entity, id),
      queryFn: () => api.get(tenantId, entity, id),
      enabled: Boolean(tenantId && id),
    }),
  searchGroups: (tenantId: RouteParam, filters: GroupSearchQuery = {}) =>
    infiniteQueryOptions<
      GroupSearchResponse,
      Error,
      InfiniteData<GroupSearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.entitySearch(tenantId, "group", filters),
      queryFn: async ({ client, pageParam }) => {
        const page = await api.searchGroups(tenantId, { ...filters, offset: pageParam });
        cacheEntityRows(client, tenantId, "group", page.groups);

        return page;
      },
      initialPageParam: 0,
      getNextPageParam: (_last, pages) => {
        const loaded = pages.reduce((count, page) => count + page.groups.length, 0);
        const total = pages.at(-1)?.total ?? 0;

        return loaded < total ? loaded : undefined;
      },
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /**
   * Server-paginated device list. The page size travels in the filters while
   * the offset is the page parameter, so every page appended to the same
   * infinite query uses one key and an offset deep link resumes from its page.
   */
  searchDevices: (
    tenantId: RouteParam,
    filters: DeviceSearchQuery = {},
    context: EnterpriseRequestContext = {},
  ) =>
    infiniteQueryOptions<
      DeviceSearchResponse,
      Error,
      InfiniteData<DeviceSearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.deviceSearch(tenantId, filters),
      queryFn: async ({ client, pageParam }) => {
        const page = await api.searchDevices(
          tenantId,
          { ...filters, offset: pageParam },
          context,
        );
        cacheEntityRows(client, tenantId, "device", page.devices);

        return page;
      },
      initialPageParam: filters.offset ?? 0,
      getNextPageParam: (lastPage, _pages, lastPageParam) => {
        const next = lastPageParam + lastPage.devices.length;

        // An empty page would otherwise keep requesting the same offset. The
        // server rejects offsets beyond the cap, so stop before that instead
        // of surfacing an error on a large fleet.
        return next > lastPageParam &&
          next < lastPage.total &&
          next <= DEVICE_SEARCH_MAX_OFFSET
          ? next
          : undefined;
      },
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /** Server-paginated directory people for assignment pickers. */
  searchUsers: (tenantId: RouteParam, filters: UserSearchQuery = {}) =>
    infiniteQueryOptions<
      UserSearchResponse,
      Error,
      InfiniteData<UserSearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.userSearch(tenantId, filters),
      queryFn: ({ pageParam }) => api.searchUsers(tenantId, { ...filters, offset: pageParam }),
      initialPageParam: 0,
      getNextPageParam: (_last, pages) => {
        const loaded = pages.reduce((count, page) => count + page.users.length, 0);
        const total = pages.at(-1)?.total ?? 0;

        return loaded < total ? loaded : undefined;
      },
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /** Server-paginated directory (IdP) groups for user-assignment pickers. */
  searchDirectoryGroups: (tenantId: RouteParam, filters: DirectoryGroupSearchQuery = {}) =>
    infiniteQueryOptions<
      DirectoryGroupSearchResponse,
      Error,
      InfiniteData<DirectoryGroupSearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.directoryGroupSearch(tenantId, filters),
      queryFn: ({ pageParam }) =>
        api.searchDirectoryGroups(tenantId, { ...filters, offset: pageParam }),
      initialPageParam: 0,
      getNextPageParam: (_last, pages) => {
        const loaded = pages.reduce((count, page) => count + page.groups.length, 0);
        const total = pages.at(-1)?.total ?? 0;

        return loaded < total ? loaded : undefined;
      },
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /** Server-paginated policy list; see `searchGroups` for the page contract. */
  searchPolicies: (tenantId: RouteParam, filters: PolicySearchQuery = {}) =>
    infiniteQueryOptions<
      PolicySearchResponse,
      Error,
      InfiniteData<PolicySearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.entitySearch(tenantId, "policy", filters),
      queryFn: async ({ client, pageParam }) => {
        const page = await api.searchPolicies(tenantId, { ...filters, offset: pageParam });
        cacheEntityRows(client, tenantId, "policy", page.policies);

        return page;
      },
      initialPageParam: 0,
      getNextPageParam: (_last, pages) => {
        const loaded = pages.reduce((count, page) => count + page.policies.length, 0);
        const total = pages.at(-1)?.total ?? 0;

        return loaded < total ? loaded : undefined;
      },
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /** Server-paginated application catalogue; see `searchGroups`. */
  searchApplications: (tenantId: RouteParam, filters: ApplicationSearchQuery = {}) =>
    infiniteQueryOptions<
      ApplicationSearchResponse,
      Error,
      InfiniteData<ApplicationSearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.entitySearch(tenantId, "application", filters),
      queryFn: ({ pageParam }) =>
        api.searchApplications(tenantId, { ...filters, offset: pageParam }),
      initialPageParam: 0,
      getNextPageParam: (_last, pages) => {
        const loaded = pages.reduce((count, page) => count + page.applications.length, 0);
        const total = pages.at(-1)?.total ?? 0;

        return loaded < total ? loaded : undefined;
      },
      // Keep the previous page visible while the new filter loads so the
      // table's "filters changed" notice describes what is on screen.
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /** Server-paginated curated software catalogue; see `searchGroups`. */
  searchSoftwareCatalogue: (tenantId: RouteParam, filters: CatalogueSearchQuery = {}) =>
    infiniteQueryOptions<
      CatalogueSearchResponse,
      Error,
      InfiniteData<CatalogueSearchResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.softwareCatalogue(tenantId, filters),
      queryFn: ({ pageParam }) =>
        api.searchSoftwareCatalogue(tenantId, { ...filters, offset: pageParam }),
      initialPageParam: 0,
      getNextPageParam: (_last, pages) => {
        const loaded = pages.reduce((count, page) => count + page.items.length, 0);
        const total = pages.at(-1)?.total ?? 0;

        return loaded < total ? loaded : undefined;
      },
      placeholderData: keepPreviousData,
      enabled: Boolean(tenantId) && !isServer,
    }),
  softwareCatalogueTitle: (tenantId: RouteParam, titleId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.softwareCatalogueTitle(tenantId, titleId),
      queryFn: () => api.getSoftwareCatalogueTitle(tenantId, titleId),
      enabled: Boolean(tenantId && titleId) && !isServer,
    }),
  };
};
