import { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import {
  VppAssignmentsResponse,
  VppAssignUsersRequest,
  VppAssignUsersResponse,
  VppFleetQuery,
  VppFleetResponse,
  VppReleaseUsersRequest,
  VppReleaseUsersResponse,
} from "../Apple.js";
import {
  EnterpriseAppleReadErrors,
  EnterpriseAppleWriteErrors,
  EnterpriseTenantReadErrors,
} from "../Errors.js";
import { TenantAdamIdParam, TenantParam } from "./Params.js";

/**
 * User-based Apps & Books assignment lives in its own group.
 *
 * `EnterpriseApi` is already at the size the declaration emitter can
 * serialise; these endpoints (and the assignments read) would push the
 * generated group type over the limit. They stay in the same served API and
 * client, just as a separate group.
 */
export const enterpriseVppUserApi = HttpApiGroup.make("EnterpriseVppUser")
  .add(
    HttpApiEndpoint.get("listVppFleet", "/v1/tenants/:tenantId/vpp/fleet", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: VppFleetQuery,
      success: VppFleetResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("listVppAssignments", "/v1/tenants/:tenantId/vpp/assignments", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: VppAssignmentsResponse,
    }),
  )
  .add(
    HttpApiEndpoint.post(
      "assignVppUsers",
      "/v1/tenants/:tenantId/vpp/assets/:adamId/assign-users",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantAdamIdParam,
        payload: VppAssignUsersRequest,
        success: VppAssignUsersResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post(
      "releaseVppUsers",
      "/v1/tenants/:tenantId/vpp/assets/:adamId/release-users",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantAdamIdParam,
        payload: VppReleaseUsersRequest,
        success: VppReleaseUsersResponse,
      },
    ),
  )
  .prefix("/api");
