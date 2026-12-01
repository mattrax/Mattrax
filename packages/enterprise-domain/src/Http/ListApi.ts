import { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import { EnterpriseTenantReadErrors } from "../Errors.js";
import { TenantParam } from "./Params.js";
import { GroupSearchQuery } from "../Search.js";
import { GroupSearchResponse } from "../Search.js";
import { PolicySearchQuery } from "../Search.js";
import { PolicySearchResponse } from "../Search.js";
import { ApplicationSearchQuery } from "../Search.js";
import { ApplicationSearchResponse } from "../Search.js";
import { UserSearchQuery } from "../Search.js";
import { DirectoryGroupSearchQuery } from "../Search.js";
import { UserSearchResponse } from "../User.js";
import { DirectoryGroupSearchResponse } from "../User.js";

/**
 * Server-paginated catalogue and directory lists.
 *
 * The unpaginated collection endpoints stay in their original groups for
 * consumers that genuinely need every row; assignment pickers use these
 * bounded, searchable variants. They live in their own group because
 * `EnterpriseApi` is already at the size the declaration emitter can
 * serialise — the same reason dashboards, attributes and scripts have groups.
 */
export const enterpriseListApi = HttpApiGroup.make("EnterpriseList")
  .add(
    HttpApiEndpoint.get("searchGroups", "/v1/tenants/:tenantId/groups/search", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: GroupSearchQuery,
      success: GroupSearchResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("searchPolicies", "/v1/tenants/:tenantId/policies/search", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: PolicySearchQuery,
      success: PolicySearchResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("searchApplications", "/v1/tenants/:tenantId/applications/search", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: ApplicationSearchQuery,
      success: ApplicationSearchResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("searchUsers", "/v1/tenants/:tenantId/users/search", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: UserSearchQuery,
      success: UserSearchResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("searchDirectoryGroups", "/v1/tenants/:tenantId/directory-groups/search", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: DirectoryGroupSearchQuery,
      success: DirectoryGroupSearchResponse,
    }),
  )
  .prefix("/api");
