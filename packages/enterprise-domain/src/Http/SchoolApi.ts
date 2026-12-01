import { HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api";
import { Schema } from "effect";
import {
  AppleSchoolManagerInfo,
  AsmAssignDeviceResponse,
  AsmDeviceInfo,
  AsmDevicesResponse,
  AsmEducationSettingsRequest,
  AsmProfileUrlResponse,
  AsmRosterSyncResponse,
  AsmSyncResponse,
  UploadAsmApiCredentialRequest,
  UploadAsmRosterCredentialRequest,
} from "../Apple.js";
import { EnterpriseAppleReadErrors, EnterpriseAppleWriteErrors } from "../Errors.js";

/** The response every mutating endpoint returns when there is nothing to say. */
const OkResponse = Schema.Struct({ status: Schema.Literal("ok") });

const TenantParam = Schema.Struct({ tenantId: Schema.String });

const TenantSerialParam = Schema.Struct({ tenantId: Schema.String, serial: Schema.String });

/**
 * Apple School Manager endpoints.
 *
 * Kept in their own group because the main Enterprise group is already at the
 * declaration emitter's size limit. ASM has two independent credentials
 * (devices and rosters), so the routes name the half they operate on instead of
 * overloading the ABM paths.
 */
export const enterpriseSchoolApi = HttpApiGroup.make("EnterpriseSchool")
  .add(
    HttpApiEndpoint.get("getAppleSchoolManager", "/v1/tenants/:tenantId/asm", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: AppleSchoolManagerInfo,
    }),
  )
  .add(
    HttpApiEndpoint.put("uploadAsmApiCredential", "/v1/tenants/:tenantId/asm/api-credential", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      payload: UploadAsmApiCredentialRequest,
      success: AppleSchoolManagerInfo,
    }),
  )
  .add(
    HttpApiEndpoint.delete("deleteAsmApiCredential", "/v1/tenants/:tenantId/asm/api-credential", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: OkResponse,
    }),
  )
  .add(
    HttpApiEndpoint.put(
      "uploadAsmRosterCredential",
      "/v1/tenants/:tenantId/asm/roster-credential",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantParam,
        payload: UploadAsmRosterCredentialRequest,
        success: AppleSchoolManagerInfo,
      },
    ),
  )
  .add(
    HttpApiEndpoint.delete(
      "deleteAsmRosterCredential",
      "/v1/tenants/:tenantId/asm/roster-credential",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantParam,
        success: OkResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post("syncAsmDevices", "/v1/tenants/:tenantId/asm/sync-devices", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: AsmSyncResponse,
    }),
  )
  .add(
    HttpApiEndpoint.post("syncAsmRoster", "/v1/tenants/:tenantId/asm/sync-roster", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: AsmRosterSyncResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("listAsmDevices", "/v1/tenants/:tenantId/asm/devices", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: AsmDevicesResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("getAsmDevice", "/v1/tenants/:tenantId/asm/devices/:serial", {
      error: EnterpriseAppleReadErrors,
      params: TenantSerialParam,
      success: AsmDeviceInfo,
    }),
  )
  .add(
    HttpApiEndpoint.post(
      "assignAsmDevice",
      "/v1/tenants/:tenantId/asm/devices/:serial/assign",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantSerialParam,
        success: AsmAssignDeviceResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.get(
      "getAsmDeviceProfileUrl",
      "/v1/tenants/:tenantId/asm/devices/:serial/profile-url",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantSerialParam,
        success: AsmProfileUrlResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.patch("updateAsmEducationSettings", "/v1/tenants/:tenantId/asm/education", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      payload: AsmEducationSettingsRequest,
      success: AppleSchoolManagerInfo,
    }),
  )
  .prefix("/api")
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax Apple School Manager API",
      description: "Apple School Manager credentials, devices and roster sync.",
    }),
  );
