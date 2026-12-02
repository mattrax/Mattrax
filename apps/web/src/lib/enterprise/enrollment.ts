import type { RouteParam, EndpointPromise } from "./transport";
import { required, endpoint } from "./transport";
import type { AndroidEnterpriseInfo, AndroidProvisioningMode, AndroidSignupResponse, AndroidSyncResponse, AbmAssignDeviceResponse, AbmDeviceInfo, AbmDevicesResponse, AbmProfileUrlResponse, AppleBusinessManagerInfo, AppleBusinessManagerSyncResponse, AppleSchoolManagerInfo, AsmAssignDeviceResponse, AsmDeviceInfo, AsmDevicesResponse, AsmProfileUrlResponse, AsmRosterSyncResponse, AsmSyncResponse, TenantEnrollmentInfo, TenantScepCaInfo, VppAssetsResponse, VppAssignUsersResponse, VppFleetResponse, VppInfo, VppInstallResponse, VppReleaseResponse, VppReleaseUsersResponse, VppSyncResponse } from "@mattrax/enterprise-domain/client";

/** MDM enrollment, APNs, ABM, VPP, Android Enterprise and SCEP. */
export const createEnrollmentClient = () => ({
  getApns: (tenantId: RouteParam) =>
    endpoint((api) => api.getApns({ params: { tenantId: required(tenantId, "tenantId") } })),
  getAppleBusinessManager: (
    tenantId: RouteParam,
  ): EndpointPromise<AppleBusinessManagerInfo, unknown> =>
    endpoint((api) =>
      api.getAppleBusinessManager({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  uploadAppleBusinessManagerToken: (
    tenantId: RouteParam,
    payload: {
      content: string;
      encoding?: "text" | "base64";
      fileName?: string;
      clientId?: string;
      keyId?: string;
      teamId?: string;
      orgId?: string;
      orgName?: string;
      scope?: "business.api" | "school.api";
    },
  ): EndpointPromise<AppleBusinessManagerInfo, unknown> =>
    endpoint((api) =>
      api.uploadAppleBusinessManagerToken({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  deleteAppleBusinessManagerToken: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.deleteAppleBusinessManagerToken({
        params: { tenantId: required(tenantId, "tenantId") },
      }),
    ),
  syncAppleBusinessManager: (
    tenantId: RouteParam,
  ): EndpointPromise<AppleBusinessManagerSyncResponse, unknown> =>
    endpoint((api) =>
      api.syncAppleBusinessManager({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  listAbmDevices: (tenantId: RouteParam): EndpointPromise<AbmDevicesResponse, unknown> =>
    endpoint((api) => api.listAbmDevices({ params: { tenantId: required(tenantId, "tenantId") } })),
  getAbmDevice: (
    tenantId: RouteParam,
    serial: RouteParam,
  ): EndpointPromise<AbmDeviceInfo, unknown> =>
    endpoint((api) =>
      api.getAbmDevice({
        params: { tenantId: required(tenantId, "tenantId"), serial: required(serial, "serial") },
      }),
    ),
  assignAbmDevice: (
    tenantId: RouteParam,
    serial: RouteParam,
  ): EndpointPromise<AbmAssignDeviceResponse, unknown> =>
    endpoint((api) =>
      api.assignAppleBusinessManagerDevice({
        params: { tenantId: required(tenantId, "tenantId"), serial: required(serial, "serial") },
      }),
    ),
  getAbmDeviceProfileUrl: (
    tenantId: RouteParam,
    serial: RouteParam,
  ): EndpointPromise<AbmProfileUrlResponse, unknown> =>
    endpoint((api) =>
      api.getAbmDeviceProfileUrl({
        params: { tenantId: required(tenantId, "tenantId"), serial: required(serial, "serial") },
      }),
    ),
  getAppleSchoolManager: (
    tenantId: RouteParam,
  ): EndpointPromise<AppleSchoolManagerInfo, unknown> =>
    endpoint((api) =>
      api.getAppleSchoolManager({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  uploadAsmApiCredential: (
    tenantId: RouteParam,
    payload: {
      content: string;
      encoding?: "text" | "base64";
      fileName?: string;
      clientId?: string;
      keyId?: string;
      teamId?: string;
      orgId?: string;
      orgName?: string;
    },
  ): EndpointPromise<AppleSchoolManagerInfo, unknown> =>
    endpoint((api) =>
      api.uploadAsmApiCredential({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  deleteAsmApiCredential: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.deleteAsmApiCredential({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  uploadAsmRosterCredential: (
    tenantId: RouteParam,
    payload: {
      content: string;
      encoding?: "text" | "base64";
      fileName?: string;
      clientId?: string;
      clientSecret?: string;
      refreshToken?: string;
      orgId?: string;
      orgName?: string;
    },
  ): EndpointPromise<AppleSchoolManagerInfo, unknown> =>
    endpoint((api) =>
      api.uploadAsmRosterCredential({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  deleteAsmRosterCredential: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.deleteAsmRosterCredential({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  syncAsmDevices: (tenantId: RouteParam): EndpointPromise<AsmSyncResponse, unknown> =>
    endpoint((api) =>
      api.syncAsmDevices({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  syncAsmRoster: (tenantId: RouteParam): EndpointPromise<AsmRosterSyncResponse, unknown> =>
    endpoint((api) => api.syncAsmRoster({ params: { tenantId: required(tenantId, "tenantId") } })),
  listAsmDevices: (tenantId: RouteParam): EndpointPromise<AsmDevicesResponse, unknown> =>
    endpoint((api) => api.listAsmDevices({ params: { tenantId: required(tenantId, "tenantId") } })),
  getAsmDevice: (
    tenantId: RouteParam,
    serial: RouteParam,
  ): EndpointPromise<AsmDeviceInfo, unknown> =>
    endpoint((api) =>
      api.getAsmDevice({
        params: { tenantId: required(tenantId, "tenantId"), serial: required(serial, "serial") },
      }),
    ),
  assignAsmDevice: (
    tenantId: RouteParam,
    serial: RouteParam,
  ): EndpointPromise<AsmAssignDeviceResponse, unknown> =>
    endpoint((api) =>
      api.assignAsmDevice({
        params: { tenantId: required(tenantId, "tenantId"), serial: required(serial, "serial") },
      }),
    ),
  getAsmDeviceProfileUrl: (
    tenantId: RouteParam,
    serial: RouteParam,
  ): EndpointPromise<AsmProfileUrlResponse, unknown> =>
    endpoint((api) =>
      api.getAsmDeviceProfileUrl({
        params: { tenantId: required(tenantId, "tenantId"), serial: required(serial, "serial") },
      }),
    ),
  updateAsmEducationSettings: (
    tenantId: RouteParam,
    payload: {
      enabled: boolean;
      sharedIpad?: {
        maximumUsers?: number | null;
        temporarySessionOnly?: boolean;
        temporarySessionTimeoutSeconds?: number | null;
        guestSessionAllowed?: boolean;
        allowIcloud?: boolean;
      };
    },
  ): EndpointPromise<AppleSchoolManagerInfo, unknown> =>
    endpoint((api) =>
      api.updateAsmEducationSettings({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  getVpp: (tenantId: RouteParam): EndpointPromise<VppInfo, unknown> =>
    endpoint((api) => api.getVpp({ params: { tenantId: required(tenantId, "tenantId") } })),
  uploadVppToken: (
    tenantId: RouteParam,
    payload: { content: string; encoding?: "text" | "base64"; fileName?: string },
  ): EndpointPromise<VppInfo, unknown> =>
    endpoint((api) =>
      api.uploadVppToken({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  deleteVppToken: (tenantId: RouteParam) =>
    endpoint((api) => api.deleteVppToken({ params: { tenantId: required(tenantId, "tenantId") } })),
  syncVpp: (tenantId: RouteParam): EndpointPromise<VppSyncResponse, unknown> =>
    endpoint((api) => api.syncVpp({ params: { tenantId: required(tenantId, "tenantId") } })),
  listVppAssets: (tenantId: RouteParam): EndpointPromise<VppAssetsResponse, unknown> =>
    endpoint((api) => api.listVppAssets({ params: { tenantId: required(tenantId, "tenantId") } })),
  listVppFleet: (
    tenantId: RouteParam,
    query: { holdersLimit?: number; holdersOffset?: number } = {},
  ): EndpointPromise<VppFleetResponse, unknown> =>
    endpoint((api) =>
      api.listVppFleet({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  listVppAssignments: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listVppAssignments({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  installVppAsset: (
    tenantId: RouteParam,
    adamId: string,
    payload: { devices?: string[]; groups?: string[] },
  ): EndpointPromise<VppInstallResponse, unknown> =>
    endpoint((api) =>
      api.installVppAsset({
        params: { tenantId: required(tenantId, "tenantId"), adamId },
        payload,
      }),
    ),
  releaseVppAsset: (
    tenantId: RouteParam,
    adamId: string,
    payload: { devices: string[] },
  ): EndpointPromise<VppReleaseResponse, unknown> =>
    endpoint((api) =>
      api.releaseVppAsset({
        params: { tenantId: required(tenantId, "tenantId"), adamId },
        payload,
      }),
    ),
  assignVppUsers: (
    tenantId: RouteParam,
    adamId: string,
    payload: { users?: string[]; userGroups?: string[] },
  ): EndpointPromise<VppAssignUsersResponse, unknown> =>
    endpoint((api) =>
      api.assignVppUsers({
        params: { tenantId: required(tenantId, "tenantId"), adamId },
        payload,
      }),
    ),
  releaseVppUsers: (
    tenantId: RouteParam,
    adamId: string,
    payload: { users: string[] },
  ): EndpointPromise<VppReleaseUsersResponse, unknown> =>
    endpoint((api) =>
      api.releaseVppUsers({
        params: { tenantId: required(tenantId, "tenantId"), adamId },
        payload,
      }),
    ),
  getTenantAndroid: (tenantId: RouteParam): EndpointPromise<AndroidEnterpriseInfo, unknown> =>
    endpoint((api) =>
      api.getTenantAndroid({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchTenantAndroid: (
    tenantId: RouteParam,
    payload: {
      enabled?: boolean;
      provisioningMode?: AndroidProvisioningMode;
      disconnect?: boolean;
    },
  ) =>
    endpoint((api) =>
      api.patchTenantAndroid({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  createAndroidSignup: (tenantId: RouteParam): EndpointPromise<AndroidSignupResponse, unknown> =>
    endpoint((api) =>
      api.createAndroidSignup({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  syncTenantAndroid: (tenantId: RouteParam): EndpointPromise<AndroidSyncResponse, unknown> =>
    endpoint((api) =>
      api.syncTenantAndroid({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  disconnectTenantAndroid: (tenantId: RouteParam) =>
    endpoint(
      (api) =>
        api.patchTenantAndroid({
          params: { tenantId: required(tenantId, "tenantId") },
          payload: { disconnect: true },
        }),
      { stepUp: "android-disconnect" },
    ),
  getTenantEnrollment: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getTenantEnrollment({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchTenantEnrollment: (
    tenantId: RouteParam,
    payload: Partial<
      Pick<
        TenantEnrollmentInfo,
        | "code"
        | "enrollmentAccess"
        | "directoryEnrollmentEnabled"
        | "enabledApple"
        | "enabledWindows"
        | "enabledAndroid"
        | "enabledAssetTag"
        | "maxDevices"
      >
    >,
  ) =>
    endpoint((api) =>
      api.patchTenantEnrollment({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  getAppleByodConfig: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getAppleByodConfig({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchAppleByodConfig: (
    tenantId: RouteParam,
    payload: { enabled?: boolean; domain?: string | null; hardwareValidationRequired?: boolean },
  ) =>
    endpoint((api) =>
      api.patchAppleByodConfig({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  testAppleByodConfig: (tenantId: RouteParam, domain: string | null) =>
    endpoint((api) =>
      api.testAppleByodConfig({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { domain },
      }),
    ),
  confirmAppleByodHardware: (tenantId: RouteParam, validated: boolean) =>
    endpoint((api) =>
      api.confirmAppleByodHardware({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { validated },
      }),
    ),
  resetTenantEnrollment: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.resetTenantEnrollment({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getTenantScepCa: (tenantId: RouteParam): EndpointPromise<TenantScepCaInfo, unknown> =>
    endpoint((api) =>
      api.getTenantScepCa({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  rotateTenantScepCa: (tenantId: RouteParam): EndpointPromise<TenantScepCaInfo, unknown> =>
    endpoint((api) =>
      api.rotateTenantScepCa({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  importTenantScepCa: (
    tenantId: RouteParam,
    payload: { certificatePem: string; privateKeyPem: string },
  ): EndpointPromise<TenantScepCaInfo, unknown> =>
    endpoint((api) =>
      api.importTenantScepCa({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  listEnrollmentAttempts: (tenantId: RouteParam, limit = 50) =>
    endpoint((api) =>
      api.listEnrollmentAttempts({
        params: { tenantId: required(tenantId, "tenantId") },
        query: { limit },
      }),
    ),
  uploadApns: (tenantId: RouteParam, payload: { email: string; cert: string }) =>
    endpoint((api) =>
      api.uploadApns({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  getApnsCsr: (tenantId: RouteParam) =>
    endpoint((api) => api.getApnsCsr({ params: { tenantId: required(tenantId, "tenantId") } })),
  getApnsIdentity: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getApnsIdentity({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
});
