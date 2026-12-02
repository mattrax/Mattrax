import type { Brand } from "effect/Brand";
import type { Effect } from "effect";
import type { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import type { HttpServerRequest } from "effect/http/HttpServerRequest";

import type {
  enterpriseAccountApi,
  enterpriseAdeApi,
  enterpriseApplicationApi,
  enterpriseApprovalApi,
  enterpriseAttributeApi,
  enterpriseCutoverApi,
  enterpriseDashboardApi,
  enterpriseDeviceHandoverApi,
  enterpriseDeviceViewApi,
  enterpriseApi,
  enterpriseGroupApi,
  enterpriseIdentityApi,
  enterpriseJobApi,
  enterpriseListApi,
  enterpriseOnboardingApi,
  enterpriseOsPolicyApi,
  enterpriseSelfServiceApi,
  enterpriseSelfServiceEntryApi,
  enterpriseSoftwareCatalogueApi,
  enterpriseSoftwareUpdateApi,
  enterpriseUserApi,
  enterpriseVppUserApi,
  enterpriseWatchApi,
  enterpriseWindowsApi,
  softwareComplianceApi,
  applicationUsageAgentApi,
  fleetMigrationApi,
  patchPolicyApi,
  restrictedSoftwareAgentApi,
  restrictedSoftwareApi,
  scriptAgentApi,
  securityApi,
  securityIngestApi,
  scriptApi,
  enterpriseSchoolApi,
} from "./Http/index.js";
import type { AUTH_API_METHODS } from "./Http/index.js";
import type { EnterpriseApiMethod } from "./Http/index.js";

/** Every group whose endpoint identifiers are literals. The auth contract is excluded. */
type EnterpriseEndpointGroup =
  | typeof enterpriseAccountApi
  | typeof enterpriseAdeApi
  | typeof enterpriseApplicationApi
  | typeof enterpriseApprovalApi
  | typeof enterpriseAttributeApi
  | typeof enterpriseCutoverApi
  | typeof enterpriseDashboardApi
  | typeof enterpriseDeviceHandoverApi
  | typeof enterpriseDeviceViewApi
  | typeof enterpriseApi
  | typeof enterpriseGroupApi
  | typeof enterpriseIdentityApi
  | typeof enterpriseJobApi
  | typeof enterpriseListApi
  | typeof enterpriseOnboardingApi
  | typeof enterpriseOsPolicyApi
  | typeof enterpriseSchoolApi
  | typeof enterpriseSelfServiceApi
  | typeof enterpriseSelfServiceEntryApi
  | typeof enterpriseSoftwareCatalogueApi
  | typeof enterpriseSoftwareUpdateApi
  | typeof enterpriseUserApi
  | typeof enterpriseVppUserApi
  | typeof enterpriseWatchApi
  | typeof enterpriseWindowsApi
  | typeof softwareComplianceApi
  | typeof applicationUsageAgentApi
  | typeof fleetMigrationApi
  | typeof restrictedSoftwareAgentApi
  | typeof restrictedSoftwareApi
  | typeof patchPolicyApi
  | typeof scriptAgentApi
  | typeof scriptApi
  | typeof securityApi
  | typeof securityIngestApi;

type EnterpriseEndpoint = HttpApiGroup.Endpoints<EnterpriseEndpointGroup>;

/** Every endpoint identifier the non-auth contract serves. */
export type EnterpriseEndpointId = HttpApiEndpoint.Identifier<EnterpriseEndpoint>;

type EndpointOf<Id extends EnterpriseEndpointId> = Extract<
  EnterpriseEndpoint,
  { readonly identifier: Id }
>;

/**
 * The factory/caller surface accepts plain ids: the branded id types protect
 * the HTTP contract, while direct callers work with strings. Widening here
 * keeps the RPC shape without forcing every caller to brand values it does not
 * interpret.
 */
type Widen<T> = T extends HttpServerRequest | Request
  ? T
  : T extends Brand<infer _>
    ? T extends number
      ? number
      : string
    : T extends ReadonlyArray<infer A>
      ? ReadonlyArray<Widen<A>>
      : T extends Date | Uint8Array
        ? T
        : T extends object
          ? { [K in keyof T]: Widen<T[K]> }
          : T;

type WidenTuple<P extends ReadonlyArray<unknown>> = { [I in keyof P]: Widen<P[I]> };

type ParamsOf<Id extends EnterpriseEndpointId> = HttpApiEndpoint.Params<EndpointOf<Id>>["Type"];
type QueryOf<Id extends EnterpriseEndpointId> = HttpApiEndpoint.Query<EndpointOf<Id>>["Type"];
type PayloadOf<Id extends EnterpriseEndpointId> = HttpApiEndpoint.Payload<EndpointOf<Id>>["Type"];
type ErrorOf<Id extends EnterpriseEndpointId> = HttpApiEndpoint.Error<EndpointOf<Id>>["Type"];
type SuccessOf<Id extends EnterpriseEndpointId> = HttpApiEndpoint.Success<EndpointOf<Id>>["Type"];

type ParamOf<Id extends EnterpriseEndpointId, Key extends keyof ParamsOf<Id>> = ParamsOf<Id>[Key];
type QueryFieldOf<
  Id extends EnterpriseEndpointId,
  Key extends keyof QueryOf<Id>,
> = QueryOf<Id>[Key];

/**
 * Endpoints whose handlers transform a structured service result before the
 * response (a download envelope, a CSV/JSON export, or an encoded report).
 * The endpoint success type is the wire shape, so the intermediate value is
 * declared here instead of widening it to unknown.
 */
type ServiceSuccessOverrides = {
  readonly downloadDeviceHandover: { readonly content: string; readonly filename: string };
  readonly downloadTenantBackup: { readonly content: string; readonly filename: string };
  readonly downloadTenantJobArtifact: { readonly content: string; readonly filename: string };
  readonly exportAccountAuditLog: {
    readonly format: "csv" | "json";
    readonly body: string;
    readonly truncated: boolean;
    readonly rowCount: number;
  };
  readonly exportAuditLog: {
    readonly format: "csv" | "json";
    readonly body: string;
    readonly truncated: boolean;
    readonly rowCount: number;
  };
  readonly exportDashboardReport: {
    readonly bytes: Uint8Array;
    readonly filename: string;
    readonly contentType: string;
  };
  readonly exportDevices: {
    readonly csv: string;
    readonly truncated: boolean;
    readonly rowCount: number;
  };
  readonly exportFleetMigration: {
    readonly format: "csv" | "json";
    readonly body: string;
    readonly truncated: boolean;
    readonly rowCount: number;
  };
};

type UnexpectedServiceSuccessOverrides = Exclude<
  keyof ServiceSuccessOverrides,
  keyof EnterpriseServiceContract<never>
>;

type ServiceSuccess<Id extends EnterpriseEndpointId> = Id extends keyof ServiceSuccessOverrides
  ? ServiceSuccessOverrides[Id]
  : SuccessOf<Id>;

/** The effect a contract method returns, with the deployment requirement channel supplied. */
type ServiceEffect<Id extends EnterpriseEndpointId, R> = Effect.Effect<
  ServiceSuccess<Id>,
  ErrorOf<Id>,
  R
>;

/**
 * Service methods served as raw routes rather than contract endpoints, so they
 * are not part of {@link EnterpriseApiMethod}.
 */
export const RAW_ROUTE_SERVICE_METHODS = [
  "appleByodDiscovery",
  "getAppleByodEnrollmentProfile",
  "uploadWindowsDiagnostics",
] as const;

type AuthApiMethod = (typeof AUTH_API_METHODS)[number];

/**
 * Every method the main enterprise service must implement: the served contract
 * except the auth group (served by {@link EnterpriseAuth}), plus the raw routes.
 */
export type EnterpriseServiceMethod =
  | Exclude<EnterpriseApiMethod, AuthApiMethod>
  | (typeof RAW_ROUTE_SERVICE_METHODS)[number];

/**
 * The typed RPC contract for the enterprise service.
 *
 * Each method mirrors one endpoint: its arguments are the endpoint path
 * parameters (in path order), then payload and query, and its result is the
 * endpoint declared success and error types. The deployment-owned services
 * are stripped by the API layer, so the tag carries this contract with
 * R = never.
 */
export type EnterpriseServiceContract<R> = {
  acceptInvitation: (
    request: HttpServerRequest,
    payload: PayloadOf<"acceptInvitation">,
  ) => ServiceEffect<"acceptInvitation", R>;
  acceptTenantOwnershipTransfer: (
    request: HttpServerRequest,
    payload: PayloadOf<"acceptTenantOwnershipTransfer">,
  ) => ServiceEffect<"acceptTenantOwnershipTransfer", R>;
  addSoftwareCatalogueTitle: (
    request: HttpServerRequest,
    tenantId: ParamOf<"addSoftwareCatalogueTitle", "tenantId">,
    titleId: ParamOf<"addSoftwareCatalogueTitle", "titleId">,
    payload: PayloadOf<"addSoftwareCatalogueTitle">,
  ) => ServiceEffect<"addSoftwareCatalogueTitle", R>;
  addUserGroupMembers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"addUserGroupMembers", "tenantId">,
    groupId: ParamOf<"addUserGroupMembers", "groupId">,
    payload: PayloadOf<"addUserGroupMembers">,
  ) => ServiceEffect<"addUserGroupMembers", R>;
  appleByodDiscovery: (
    host: string,
  ) => Effect.Effect<{ readonly status: number; readonly body: unknown }, never, R>;
  approveAccountRecovery: (
    request: HttpServerRequest,
    tenantId: ParamOf<"approveAccountRecovery", "tenantId">,
    payload: PayloadOf<"approveAccountRecovery">,
  ) => ServiceEffect<"approveAccountRecovery", R>;
  approveApprovalRequest: (
    request: HttpServerRequest,
    tenantId: ParamOf<"approveApprovalRequest", "tenantId">,
    approvalId: ParamOf<"approveApprovalRequest", "approvalId">,
    payload: PayloadOf<"approveApprovalRequest">,
  ) => ServiceEffect<"approveApprovalRequest", R>;
  assignAsmDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"assignAsmDevice", "tenantId">,
    serial: ParamOf<"assignAsmDevice", "serial">,
  ) => ServiceEffect<"assignAsmDevice", R>;
  assignAppleBusinessManagerDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"assignAppleBusinessManagerDevice", "tenantId">,
    serial: ParamOf<"assignAppleBusinessManagerDevice", "serial">,
  ) => ServiceEffect<"assignAppleBusinessManagerDevice", R>;
  assignVppUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"assignVppUsers", "tenantId">,
    adamId: ParamOf<"assignVppUsers", "adamId">,
    payload: PayloadOf<"assignVppUsers">,
  ) => ServiceEffect<"assignVppUsers", R>;
  assignAutopilotProfile: (
    request: HttpServerRequest,
    tenantId: ParamOf<"assignAutopilotProfile", "tenantId">,
    profileId: ParamOf<"assignAutopilotProfile", "profileId">,
    payload: PayloadOf<"assignAutopilotProfile">,
  ) => ServiceEffect<"assignAutopilotProfile", R>;
  beginStepUpPasskey: (
    request: HttpServerRequest,
    payload: PayloadOf<"beginStepUpPasskey">,
  ) => ServiceEffect<"beginStepUpPasskey", R>;
  billing: (
    request: HttpServerRequest,
    tenantId: ParamOf<"billing", "tenantId">,
  ) => ServiceEffect<"billing", R>;
  billingCheckout: (
    request: HttpServerRequest,
    tenantId: ParamOf<"billingCheckout", "tenantId">,
    payload: PayloadOf<"billingCheckout">,
  ) => ServiceEffect<"billingCheckout", R>;
  billingInvoices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"billingInvoices", "tenantId">,
  ) => ServiceEffect<"billingInvoices", R>;
  billingPortal: (
    request: HttpServerRequest,
    tenantId: ParamOf<"billingPortal", "tenantId">,
    payload: PayloadOf<"billingPortal">,
  ) => ServiceEffect<"billingPortal", R>;
  bindAppleUserIdentity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"bindAppleUserIdentity", "tenantId">,
    id: ParamOf<"bindAppleUserIdentity", "id">,
    userId: ParamOf<"bindAppleUserIdentity", "userId">,
    payload: PayloadOf<"bindAppleUserIdentity">,
  ) => ServiceEffect<"bindAppleUserIdentity", R>;
  bootstrap: (request: HttpServerRequest) => ServiceEffect<"bootstrap", R>;
  cancelApprovalRequest: (
    request: HttpServerRequest,
    tenantId: ParamOf<"cancelApprovalRequest", "tenantId">,
    approvalId: ParamOf<"cancelApprovalRequest", "approvalId">,
  ) => ServiceEffect<"cancelApprovalRequest", R>;
  cancelEmailChange: (
    request: HttpServerRequest,
    payload: PayloadOf<"cancelEmailChange">,
  ) => ServiceEffect<"cancelEmailChange", R>;
  cancelTenantInvitation: (
    request: HttpServerRequest,
    tenantId: ParamOf<"cancelTenantInvitation", "tenantId">,
    invitationId: ParamOf<"cancelTenantInvitation", "invitationId">,
  ) => ServiceEffect<"cancelTenantInvitation", R>;
  cancelTenantOwnershipTransfer: (
    request: HttpServerRequest,
    tenantId: ParamOf<"cancelTenantOwnershipTransfer", "tenantId">,
  ) => ServiceEffect<"cancelTenantOwnershipTransfer", R>;
  collectDeviceAttribute: (
    request: HttpServerRequest,
    tenantId: ParamOf<"collectDeviceAttribute", "tenantId">,
    id: ParamOf<"collectDeviceAttribute", "id">,
    attributeId: ParamOf<"collectDeviceAttribute", "attributeId">,
  ) => ServiceEffect<"collectDeviceAttribute", R>;
  completeStepUpPasskey: (
    request: HttpServerRequest,
    payload: PayloadOf<"completeStepUpPasskey">,
  ) => ServiceEffect<"completeStepUpPasskey", R>;
  confirmAppleByodHardware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"confirmAppleByodHardware", "tenantId">,
    payload: PayloadOf<"confirmAppleByodHardware">,
  ) => ServiceEffect<"confirmAppleByodHardware", R>;
  confirmFleetMigrationEntry: (
    request: HttpServerRequest,
    tenantId: ParamOf<"confirmFleetMigrationEntry", "tenantId">,
    migrationId: ParamOf<"confirmFleetMigrationEntry", "migrationId">,
    entryId: ParamOf<"confirmFleetMigrationEntry", "entryId">,
  ) => ServiceEffect<"confirmFleetMigrationEntry", R>;
  createAndroidSignup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createAndroidSignup", "tenantId">,
  ) => ServiceEffect<"createAndroidSignup", R>;
  createApiToken: (
    request: HttpServerRequest,
    payload: PayloadOf<"createApiToken">,
  ) => ServiceEffect<"createApiToken", R>;
  createApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createApplication", "tenantId">,
    payload: PayloadOf<"createApplication">,
  ) => ServiceEffect<"createApplication", R>;
  createApprovalPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createApprovalPolicy", "tenantId">,
    payload: PayloadOf<"createApprovalPolicy">,
  ) => ServiceEffect<"createApprovalPolicy", R>;
  createAttribute: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createAttribute", "tenantId">,
    payload: PayloadOf<"createAttribute">,
  ) => ServiceEffect<"createAttribute", R>;
  createAutopilotProfile: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createAutopilotProfile", "tenantId">,
    payload: PayloadOf<"createAutopilotProfile">,
  ) => ServiceEffect<"createAutopilotProfile", R>;
  createDashboard: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createDashboard", "tenantId">,
    payload: PayloadOf<"createDashboard">,
  ) => ServiceEffect<"createDashboard", R>;
  createDashboardReport: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createDashboardReport", "tenantId">,
    dashboardId: ParamOf<"createDashboardReport", "dashboardId">,
    payload: PayloadOf<"createDashboardReport">,
  ) => ServiceEffect<"createDashboardReport", R>;
  createDashboardWidget: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createDashboardWidget", "tenantId">,
    dashboardId: ParamOf<"createDashboardWidget", "dashboardId">,
    payload: PayloadOf<"createDashboardWidget">,
  ) => ServiceEffect<"createDashboardWidget", R>;
  createDeviceHandover: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createDeviceHandover", "tenantId">,
    payload: PayloadOf<"createDeviceHandover">,
  ) => ServiceEffect<"createDeviceHandover", R>;
  createDeviceView: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createDeviceView", "tenantId">,
    payload: PayloadOf<"createDeviceView">,
  ) => ServiceEffect<"createDeviceView", R>;
  createLicensedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createLicensedSoftware", "tenantId">,
    payload: PayloadOf<"createLicensedSoftware">,
  ) => ServiceEffect<"createLicensedSoftware", R>;
  createFleetMigration: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createFleetMigration", "tenantId">,
    payload: PayloadOf<"createFleetMigration">,
  ) => ServiceEffect<"createFleetMigration", R>;
  createGroup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createGroup", "tenantId">,
    payload: PayloadOf<"createGroup">,
  ) => ServiceEffect<"createGroup", R>;
  createPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createPolicy", "tenantId">,
    payload: PayloadOf<"createPolicy">,
  ) => ServiceEffect<"createPolicy", R>;
  createPatchPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createPatchPolicy", "tenantId">,
    payload: PayloadOf<"createPatchPolicy">,
  ) => ServiceEffect<"createPatchPolicy", R>;
  deletePatchPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deletePatchPolicy", "tenantId">,
    id: ParamOf<"deletePatchPolicy", "id">,
  ) => ServiceEffect<"deletePatchPolicy", R>;
  getDevicePatchStatus: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDevicePatchStatus", "tenantId">,
    id: ParamOf<"getDevicePatchStatus", "id">,
  ) => ServiceEffect<"getDevicePatchStatus", R>;
  getPatchPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getPatchPolicy", "tenantId">,
    id: ParamOf<"getPatchPolicy", "id">,
  ) => ServiceEffect<"getPatchPolicy", R>;
  listPatchPolicies: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listPatchPolicies", "tenantId">,
  ) => ServiceEffect<"listPatchPolicies", R>;
  patchPatchPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchPatchPolicy", "tenantId">,
    id: ParamOf<"patchPatchPolicy", "id">,
    payload: PayloadOf<"patchPatchPolicy">,
  ) => ServiceEffect<"patchPatchPolicy", R>;
  queuePatchPolicyUpdates: (
    request: HttpServerRequest,
    tenantId: ParamOf<"queuePatchPolicyUpdates", "tenantId">,
    id: ParamOf<"queuePatchPolicyUpdates", "id">,
    payload: PayloadOf<"queuePatchPolicyUpdates">,
  ) => ServiceEffect<"queuePatchPolicyUpdates", R>;
  createRestrictedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createRestrictedSoftware", "tenantId">,
    payload: PayloadOf<"createRestrictedSoftware">,
  ) => ServiceEffect<"createRestrictedSoftware", R>;
  createScimToken: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createScimToken", "tenantId">,
    payload: PayloadOf<"createScimToken">,
  ) => ServiceEffect<"createScimToken", R>;
  createScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createScript", "tenantId">,
    payload: PayloadOf<"createScript">,
  ) => ServiceEffect<"createScript", R>;
  createTenant: (
    request: HttpServerRequest,
    payload: PayloadOf<"createTenant">,
  ) => ServiceEffect<"createTenant", R>;
  createTenantRole: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createTenantRole", "tenantId">,
    payload: PayloadOf<"createTenantRole">,
  ) => ServiceEffect<"createTenantRole", R>;
  createWebhookEndpoint: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createWebhookEndpoint", "tenantId">,
    payload: PayloadOf<"createWebhookEndpoint">,
  ) => ServiceEffect<"createWebhookEndpoint", R>;
  deleteAsmApiCredential: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteAsmApiCredential", "tenantId">,
  ) => ServiceEffect<"deleteAsmApiCredential", R>;
  deleteAsmRosterCredential: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteAsmRosterCredential", "tenantId">,
  ) => ServiceEffect<"deleteAsmRosterCredential", R>;
  deleteAppleBusinessManagerToken: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteAppleBusinessManagerToken", "tenantId">,
  ) => ServiceEffect<"deleteAppleBusinessManagerToken", R>;
  deleteApplications: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteApplications", "tenantId">,
    payload: PayloadOf<"deleteApplications">,
  ) => ServiceEffect<"deleteApplications", R>;
  deleteApprovalPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteApprovalPolicy", "tenantId">,
    policyId: ParamOf<"deleteApprovalPolicy", "policyId">,
  ) => ServiceEffect<"deleteApprovalPolicy", R>;
  deleteAttribute: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteAttribute", "tenantId">,
    attributeId: ParamOf<"deleteAttribute", "attributeId">,
  ) => ServiceEffect<"deleteAttribute", R>;
  deleteAutopilotDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteAutopilotDevice", "tenantId">,
    serial: ParamOf<"deleteAutopilotDevice", "serial">,
  ) => ServiceEffect<"deleteAutopilotDevice", R>;
  deleteDashboard: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDashboard", "tenantId">,
    dashboardId: ParamOf<"deleteDashboard", "dashboardId">,
  ) => ServiceEffect<"deleteDashboard", R>;
  deleteDashboardReport: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDashboardReport", "tenantId">,
    dashboardId: ParamOf<"deleteDashboardReport", "dashboardId">,
    reportId: ParamOf<"deleteDashboardReport", "reportId">,
  ) => ServiceEffect<"deleteDashboardReport", R>;
  deleteDashboardWidget: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDashboardWidget", "tenantId">,
    dashboardId: ParamOf<"deleteDashboardWidget", "dashboardId">,
    widgetId: ParamOf<"deleteDashboardWidget", "widgetId">,
  ) => ServiceEffect<"deleteDashboardWidget", R>;
  deleteDevicePreRegistration: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDevicePreRegistration", "tenantId">,
    id: ParamOf<"deleteDevicePreRegistration", "id">,
  ) => ServiceEffect<"deleteDevicePreRegistration", R>;
  deleteDevicePreRegistrations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDevicePreRegistrations", "tenantId">,
    payload: PayloadOf<"deleteDevicePreRegistrations">,
  ) => ServiceEffect<"deleteDevicePreRegistrations", R>;
  deleteDeviceView: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDeviceView", "tenantId">,
    viewId: ParamOf<"deleteDeviceView", "viewId">,
  ) => ServiceEffect<"deleteDeviceView", R>;
  deleteDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteDevices", "tenantId">,
    payload: PayloadOf<"deleteDevices">,
  ) => ServiceEffect<"deleteDevices", R>;
  deleteLicensedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteLicensedSoftware", "tenantId">,
    id: ParamOf<"deleteLicensedSoftware", "id">,
  ) => ServiceEffect<"deleteLicensedSoftware", R>;
  deleteFleetMigration: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteFleetMigration", "tenantId">,
    migrationId: ParamOf<"deleteFleetMigration", "migrationId">,
  ) => ServiceEffect<"deleteFleetMigration", R>;
  deleteGoogleDirectoryCredentials: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteGoogleDirectoryCredentials", "tenantId">,
  ) => ServiceEffect<"deleteGoogleDirectoryCredentials", R>;
  deleteGroups: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteGroups", "tenantId">,
    payload: PayloadOf<"deleteGroups">,
  ) => ServiceEffect<"deleteGroups", R>;
  deleteMe: (
    request: HttpServerRequest,
    payload: PayloadOf<"deleteMe">,
  ) => ServiceEffect<"deleteMe", R>;
  deletePolicies: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deletePolicies", "tenantId">,
    payload: PayloadOf<"deletePolicies">,
  ) => ServiceEffect<"deletePolicies", R>;
  deleteRestrictedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteRestrictedSoftware", "tenantId">,
    id: ParamOf<"deleteRestrictedSoftware", "id">,
  ) => ServiceEffect<"deleteRestrictedSoftware", R>;
  deleteScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteScript", "tenantId">,
    id: ParamOf<"deleteScript", "id">,
  ) => ServiceEffect<"deleteScript", R>;
  deleteTenant: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteTenant", "tenantId">,
  ) => ServiceEffect<"deleteTenant", R>;
  deleteTenantBackup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteTenantBackup", "tenantId">,
    id: ParamOf<"deleteTenantBackup", "id">,
  ) => ServiceEffect<"deleteTenantBackup", R>;
  deleteTenantRole: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteTenantRole", "tenantId">,
    roleId: ParamOf<"deleteTenantRole", "roleId">,
  ) => ServiceEffect<"deleteTenantRole", R>;
  deleteVppToken: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteVppToken", "tenantId">,
  ) => ServiceEffect<"deleteVppToken", R>;
  deleteWebhookEndpoint: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteWebhookEndpoint", "tenantId">,
    webhookId: ParamOf<"deleteWebhookEndpoint", "webhookId">,
  ) => ServiceEffect<"deleteWebhookEndpoint", R>;
  deviceAction: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deviceAction", "tenantId">,
    id: ParamOf<"deviceAction", "id">,
    payload: PayloadOf<"deviceAction">,
  ) => ServiceEffect<"deviceAction", R>;
  deviceAppleUserAction: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deviceAppleUserAction", "tenantId">,
    id: ParamOf<"deviceAppleUserAction", "id">,
    userId: ParamOf<"deviceAppleUserAction", "userId">,
    payload: PayloadOf<"deviceAppleUserAction">,
  ) => ServiceEffect<"deviceAppleUserAction", R>;
  deviceHandoverImpact: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deviceHandoverImpact", "tenantId">,
    payload: PayloadOf<"deviceHandoverImpact">,
  ) => ServiceEffect<"deviceHandoverImpact", R>;
  deviceUnenroll: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deviceUnenroll", "tenantId">,
    id: ParamOf<"deviceUnenroll", "id">,
  ) => ServiceEffect<"deviceUnenroll", R>;
  downloadApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadApplication", "tenantId">,
    id: ParamOf<"downloadApplication", "id">,
    sha256: ParamOf<"downloadApplication", "sha256">,
  ) => ServiceEffect<"downloadApplication", R>;
  downloadApplicationInstaller: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadApplicationInstaller", "tenantId">,
    id: ParamOf<"downloadApplicationInstaller", "id">,
    installerId: ParamOf<"downloadApplicationInstaller", "installerId">,
    sha256: ParamOf<"downloadApplicationInstaller", "sha256">,
  ) => ServiceEffect<"downloadApplicationInstaller", R>;
  downloadDeviceDiagnostics: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadDeviceDiagnostics", "tenantId">,
    id: ParamOf<"downloadDeviceDiagnostics", "id">,
    archiveId: ParamOf<"downloadDeviceDiagnostics", "archiveId">,
    query: QueryOf<"downloadDeviceDiagnostics">,
  ) => ServiceEffect<"downloadDeviceDiagnostics", R>;
  downloadDeviceHandover: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadDeviceHandover", "tenantId">,
    archiveId: ParamOf<"downloadDeviceHandover", "archiveId">,
    query: QueryOf<"downloadDeviceHandover">,
  ) => ServiceEffect<"downloadDeviceHandover", R>;
  downloadPolicyApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadPolicyApplication", "tenantId">,
    id: ParamOf<"downloadPolicyApplication", "id">,
    sha256: ParamOf<"downloadPolicyApplication", "sha256">,
  ) => ServiceEffect<"downloadPolicyApplication", R>;
  downloadTenantBackup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadTenantBackup", "tenantId">,
    id: ParamOf<"downloadTenantBackup", "id">,
  ) => ServiceEffect<"downloadTenantBackup", R>;
  downloadTenantJobArtifact: (
    request: HttpServerRequest,
    tenantId: ParamOf<"downloadTenantJobArtifact", "tenantId">,
    jobId: ParamOf<"downloadTenantJobArtifact", "jobId">,
  ) => ServiceEffect<"downloadTenantJobArtifact", R>;
  getTenantJob: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantJob", "tenantId">,
    jobId: ParamOf<"getTenantJob", "jobId">,
  ) => ServiceEffect<"getTenantJob", R>;
  listTenantJobs: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listTenantJobs", "tenantId">,
    query: QueryOf<"listTenantJobs">,
  ) => ServiceEffect<"listTenantJobs", R>;
  duplicateGroup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"duplicateGroup", "tenantId">,
    id: ParamOf<"duplicateGroup", "id">,
    payload: PayloadOf<"duplicateGroup">,
  ) => ServiceEffect<"duplicateGroup", R>;
  duplicatePolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"duplicatePolicy", "tenantId">,
    id: ParamOf<"duplicatePolicy", "id">,
    payload: PayloadOf<"duplicatePolicy">,
  ) => ServiceEffect<"duplicatePolicy", R>;
  enrollAdeDevice: (
    body: Uint8Array,
  ) => Effect.Effect<
    { readonly profile: Uint8Array; readonly filename: string },
    ErrorOf<"enrollAdeDevice">,
    R
  >;
  exportAccountAuditLog: (
    request: HttpServerRequest,
    query: QueryOf<"exportAccountAuditLog">,
  ) => ServiceEffect<"exportAccountAuditLog", R>;
  exportAuditLog: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportAuditLog", "tenantId">,
    query: QueryOf<"exportAuditLog">,
  ) => ServiceEffect<"exportAuditLog", R>;
  exportDashboardReport: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportDashboardReport", "tenantId">,
    dashboardId: ParamOf<"exportDashboardReport", "dashboardId">,
    query: QueryOf<"exportDashboardReport">,
  ) => ServiceEffect<"exportDashboardReport", R>;
  exportSoftwareCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportSoftwareCompliance", "tenantId">,
  ) => ServiceEffect<"exportSoftwareCompliance", R>;
  exportDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportDevices", "tenantId">,
    query: QueryOf<"exportDevices">,
  ) => ServiceEffect<"exportDevices", R>;
  exportFleetMigration: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportFleetMigration", "tenantId">,
    migrationId: ParamOf<"exportFleetMigration", "migrationId">,
    query: QueryOf<"exportFleetMigration">,
  ) => ServiceEffect<"exportFleetMigration", R>;
  exportTenant: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportTenant", "tenantId">,
    query: QueryOf<"exportTenant">,
  ) => ServiceEffect<"exportTenant", R>;
  exportTenantCutover: (
    request: HttpServerRequest,
    tenantId: ParamOf<"exportTenantCutover", "tenantId">,
    payload: PayloadOf<"exportTenantCutover">,
  ) => ServiceEffect<"exportTenantCutover", R>;
  extractMobileconfig: (
    request: HttpServerRequest,
    payload: PayloadOf<"extractMobileconfig">,
  ) => ServiceEffect<"extractMobileconfig", R>;
  generateAppleFdeEscrowKey: (
    request: HttpServerRequest,
    tenantId: ParamOf<"generateAppleFdeEscrowKey", "tenantId">,
  ) => ServiceEffect<"generateAppleFdeEscrowKey", R>;
  getAbmDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAbmDevice", "tenantId">,
    serial: ParamOf<"getAbmDevice", "serial">,
  ) => ServiceEffect<"getAbmDevice", R>;
  getAbmDeviceProfileUrl: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAbmDeviceProfileUrl", "tenantId">,
    serial: ParamOf<"getAbmDeviceProfileUrl", "serial">,
  ) => ServiceEffect<"getAbmDeviceProfileUrl", R>;
  getAccountDeletion: (request: HttpServerRequest) => ServiceEffect<"getAccountDeletion", R>;
  getAdeEnrollmentProfile: (
    token: ParamOf<"getAdeEnrollmentProfile", "token">,
  ) => Effect.Effect<
    { readonly profile: Uint8Array; readonly filename: string },
    ErrorOf<"getAdeEnrollmentProfile">,
    R
  >;
  getApns: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApns", "tenantId">,
  ) => ServiceEffect<"getApns", R>;
  getApnsCsr: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApnsCsr", "tenantId">,
  ) => ServiceEffect<"getApnsCsr", R>;
  getApnsIdentity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApnsIdentity", "tenantId">,
  ) => ServiceEffect<"getApnsIdentity", R>;
  getAppleSchoolManager: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAppleSchoolManager", "tenantId">,
  ) => ServiceEffect<"getAppleSchoolManager", R>;
  getAsmDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAsmDevice", "tenantId">,
    serial: ParamOf<"getAsmDevice", "serial">,
  ) => ServiceEffect<"getAsmDevice", R>;
  getAsmDeviceProfileUrl: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAsmDeviceProfileUrl", "tenantId">,
    serial: ParamOf<"getAsmDeviceProfileUrl", "serial">,
  ) => ServiceEffect<"getAsmDeviceProfileUrl", R>;
  getAppleBusinessManager: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAppleBusinessManager", "tenantId">,
  ) => ServiceEffect<"getAppleBusinessManager", R>;
  getAppleByodConfig: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAppleByodConfig", "tenantId">,
  ) => ServiceEffect<"getAppleByodConfig", R>;
  getAppleByodEnrollmentProfile: (input: {
    readonly organizationId: string;
    readonly managedAppleAccount: string;
    readonly byodEnrollmentId: string;
  }) => Effect.Effect<{ readonly profile: Uint8Array; readonly filename: string }, unknown, R>;
  getAppleEnrollmentProfile: (
    enrollmentId: ParamOf<"getAppleEnrollmentProfile", "id">,
    code: QueryFieldOf<"getAppleEnrollmentProfile", "code">,
    options?: {
      readonly platform?: string | null;
      readonly ip?: string | null;
      readonly userAgent?: string | null;
      readonly headers?: Readonly<Record<string, string | undefined>>;
    },
  ) => Effect.Effect<
    { readonly profile: Uint8Array; readonly filename: string },
    ErrorOf<"getAppleEnrollmentProfile">,
    R
  >;
  getAppleWatchEnrollmentProfile: (
    token: ParamOf<"getAppleWatchEnrollmentProfile", "token">,
    options?: { readonly ip?: string | null },
  ) => Effect.Effect<
    { readonly profile: Uint8Array; readonly filename: string },
    ErrorOf<"getAppleWatchEnrollmentProfile">,
    R
  >;
  getAppleFdeEscrowKey: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAppleFdeEscrowKey", "tenantId">,
  ) => ServiceEffect<"getAppleFdeEscrowKey", R>;
  getApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApplication", "tenantId">,
    id: ParamOf<"getApplication", "id">,
  ) => ServiceEffect<"getApplication", R>;
  getApplicationInventory: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApplicationInventory", "tenantId">,
    query: QueryOf<"getApplicationInventory">,
  ) => ServiceEffect<"getApplicationInventory", R>;
  getApprovalRequest: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApprovalRequest", "tenantId">,
    approvalId: ParamOf<"getApprovalRequest", "approvalId">,
  ) => ServiceEffect<"getApprovalRequest", R>;
  getAutopilotSettings: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getAutopilotSettings", "tenantId">,
  ) => ServiceEffect<"getAutopilotSettings", R>;
  getCredentialHealth: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getCredentialHealth", "tenantId">,
  ) => ServiceEffect<"getCredentialHealth", R>;
  getDashboard: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDashboard", "tenantId">,
    dashboardId: ParamOf<"getDashboard", "dashboardId">,
  ) => ServiceEffect<"getDashboard", R>;
  getDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDevice", "tenantId">,
    id: ParamOf<"getDevice", "id">,
  ) => ServiceEffect<"getDevice", R>;
  getDeviceActivationLockBypassCode: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceActivationLockBypassCode", "tenantId">,
    id: ParamOf<"getDeviceActivationLockBypassCode", "id">,
  ) => ServiceEffect<"getDeviceActivationLockBypassCode", R>;
  getDeviceActivity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceActivity", "tenantId">,
    id: ParamOf<"getDeviceActivity", "id">,
    query: QueryOf<"getDeviceActivity">,
  ) => ServiceEffect<"getDeviceActivity", R>;
  getDeviceEffectivePolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceEffectivePolicy", "tenantId">,
    id: ParamOf<"getDeviceEffectivePolicy", "id">,
  ) => ServiceEffect<"getDeviceEffectivePolicy", R>;
  getDeviceHealth: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceHealth", "tenantId">,
    id: ParamOf<"getDeviceHealth", "id">,
  ) => ServiceEffect<"getDeviceHealth", R>;
  getDeviceHealthSummary: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceHealthSummary", "tenantId">,
  ) => ServiceEffect<"getDeviceHealthSummary", R>;
  getDeviceLapsPassword: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceLapsPassword", "tenantId">,
    id: ParamOf<"getDeviceLapsPassword", "id">,
    query: QueryOf<"getDeviceLapsPassword">,
  ) => ServiceEffect<"getDeviceLapsPassword", R>;
  getDeviceLocalAdmin: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceLocalAdmin", "tenantId">,
    id: ParamOf<"getDeviceLocalAdmin", "id">,
  ) => ServiceEffect<"getDeviceLocalAdmin", R>;
  getDevicePushHealth: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDevicePushHealth", "tenantId">,
  ) => ServiceEffect<"getDevicePushHealth", R>;
  getDeviceRecoveryKey: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceRecoveryKey", "tenantId">,
    id: ParamOf<"getDeviceRecoveryKey", "id">,
  ) => ServiceEffect<"getDeviceRecoveryKey", R>;
  getDeviceRestrictedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceRestrictedSoftware", "tenantId">,
    id: ParamOf<"getDeviceRestrictedSoftware", "id">,
  ) => ServiceEffect<"getDeviceRestrictedSoftware", R>;
  getDeviceUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceUsers", "tenantId">,
    id: ParamOf<"getDeviceUsers", "id">,
  ) => ServiceEffect<"getDeviceUsers", R>;
  getDeviceWindowsSecurity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceWindowsSecurity", "tenantId">,
    id: ParamOf<"getDeviceWindowsSecurity", "id">,
  ) => ServiceEffect<"getDeviceWindowsSecurity", R>;
  getEnrollment: (
    enrollmentId: ParamOf<"getEnrollment", "id">,
    code: QueryFieldOf<"getEnrollment", "code">,
    options?: {
      readonly platform?: string | null;
      readonly ip?: string | null;
      readonly userAgent?: string | null;
      readonly headers?: Readonly<Record<string, string | undefined>>;
    },
  ) => Effect.Effect<SuccessOf<"getEnrollment">, ErrorOf<"getEnrollment">, R>;
  getEntraCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getEntraCompliance", "tenantId">,
  ) => ServiceEffect<"getEntraCompliance", R>;
  getEntraDirectorySync: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getEntraDirectorySync", "tenantId">,
  ) => ServiceEffect<"getEntraDirectorySync", R>;
  getFleetMigration: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getFleetMigration", "tenantId">,
    migrationId: ParamOf<"getFleetMigration", "migrationId">,
  ) => ServiceEffect<"getFleetMigration", R>;
  getGoogleDirectorySync: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getGoogleDirectorySync", "tenantId">,
  ) => ServiceEffect<"getGoogleDirectorySync", R>;
  getGroup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getGroup", "tenantId">,
    id: ParamOf<"getGroup", "id">,
  ) => ServiceEffect<"getGroup", R>;
  getGroupScope: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getGroupScope", "tenantId">,
    id: ParamOf<"getGroupScope", "id">,
  ) => ServiceEffect<"getGroupScope", R>;
  getMcpContext: (request: HttpServerRequest) => ServiceEffect<"getMcpContext", R>;
  getOsFleet: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getOsFleet", "tenantId">,
  ) => ServiceEffect<"getOsFleet", R>;
  getPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getPolicy", "tenantId">,
    id: ParamOf<"getPolicy", "id">,
  ) => ServiceEffect<"getPolicy", R>;
  getPolicyAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getPolicyAssignments", "tenantId">,
    id: ParamOf<"getPolicyAssignments", "id">,
  ) => ServiceEffect<"getPolicyAssignments", R>;
  getPolicyDeploymentDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getPolicyDeploymentDevices", "tenantId">,
    id: ParamOf<"getPolicyDeploymentDevices", "id">,
    version: ParamOf<"getPolicyDeploymentDevices", "version">,
    query: QueryOf<"getPolicyDeploymentDevices">,
  ) => ServiceEffect<"getPolicyDeploymentDevices", R>;
  getPolicyScope: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getPolicyScope", "tenantId">,
    id: ParamOf<"getPolicyScope", "id">,
  ) => ServiceEffect<"getPolicyScope", R>;
  getPolicyVariables: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getPolicyVariables", "tenantId">,
  ) => ServiceEffect<"getPolicyVariables", R>;
  getRestrictedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getRestrictedSoftware", "tenantId">,
    id: ParamOf<"getRestrictedSoftware", "id">,
  ) => ServiceEffect<"getRestrictedSoftware", R>;
  getSecurityOverview: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSecurityOverview", "tenantId">,
  ) => ServiceEffect<"getSecurityOverview", R>;
  getDeviceSecurity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getDeviceSecurity", "tenantId">,
    id: ParamOf<"getDeviceSecurity", "id">,
  ) => ServiceEffect<"getDeviceSecurity", R>;
  listSecurityEvents: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listSecurityEvents", "tenantId">,
    query: QueryOf<"listSecurityEvents">,
  ) => ServiceEffect<"listSecurityEvents", R>;
  patchSecuritySettings: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchSecuritySettings", "tenantId">,
    payload: PayloadOf<"patchSecuritySettings">,
  ) => ServiceEffect<"patchSecuritySettings", R>;
  createSecurityProvider: (
    request: HttpServerRequest,
    tenantId: ParamOf<"createSecurityProvider", "tenantId">,
    payload: PayloadOf<"createSecurityProvider">,
  ) => ServiceEffect<"createSecurityProvider", R>;
  patchSecurityProvider: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchSecurityProvider", "tenantId">,
    providerId: ParamOf<"patchSecurityProvider", "providerId">,
    payload: PayloadOf<"patchSecurityProvider">,
  ) => ServiceEffect<"patchSecurityProvider", R>;
  deleteSecurityProvider: (
    request: HttpServerRequest,
    tenantId: ParamOf<"deleteSecurityProvider", "tenantId">,
    providerId: ParamOf<"deleteSecurityProvider", "providerId">,
  ) => ServiceEffect<"deleteSecurityProvider", R>;
  reportSecurityAgent: (
    request: HttpServerRequest,
    payload: PayloadOf<"reportSecurityAgent">,
  ) => ServiceEffect<"reportSecurityAgent", R>;
  ingestSecurityWebhook: (
    request: HttpServerRequest,
    payload: PayloadOf<"ingestSecurityWebhook">,
  ) => ServiceEffect<"ingestSecurityWebhook", R>;
  getScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getScript", "tenantId">,
    id: ParamOf<"getScript", "id">,
  ) => ServiceEffect<"getScript", R>;
  getScriptAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getScriptAssignments", "tenantId">,
    id: ParamOf<"getScriptAssignments", "id">,
  ) => ServiceEffect<"getScriptAssignments", R>;
  getScriptSettings: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getScriptSettings", "tenantId">,
  ) => ServiceEffect<"getScriptSettings", R>;
  getSoftwareCatalogueTitle: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSoftwareCatalogueTitle", "tenantId">,
    titleId: ParamOf<"getSoftwareCatalogueTitle", "titleId">,
  ) => ServiceEffect<"getSoftwareCatalogueTitle", R>;
  getSoftwareUpdateSummary: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSoftwareUpdateSummary", "tenantId">,
  ) => ServiceEffect<"getSoftwareUpdateSummary", R>;
  getSsoConfig: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSsoConfig", "tenantId">,
  ) => ServiceEffect<"getSsoConfig", R>;
  getTenant: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenant", "tenantId">,
  ) => ServiceEffect<"getTenant", R>;
  getTenantAndroid: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantAndroid", "tenantId">,
  ) => ServiceEffect<"getTenantAndroid", R>;
  getTenantCutoverPreflight: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantCutoverPreflight", "tenantId">,
    query: QueryOf<"getTenantCutoverPreflight">,
  ) => ServiceEffect<"getTenantCutoverPreflight", R>;
  getTenantEnrollment: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantEnrollment", "tenantId">,
  ) => ServiceEffect<"getTenantEnrollment", R>;
  getTenantInvitationOptions: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantInvitationOptions", "tenantId">,
  ) => ServiceEffect<"getTenantInvitationOptions", R>;
  getTenantOnboarding: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantOnboarding", "tenantId">,
  ) => ServiceEffect<"getTenantOnboarding", R>;
  getApplicationCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getApplicationCompliance", "tenantId">,
    applicationId: ParamOf<"getApplicationCompliance", "applicationId">,
  ) => ServiceEffect<"getApplicationCompliance", R>;
  getSoftwareCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSoftwareCompliance", "tenantId">,
  ) => ServiceEffect<"getSoftwareCompliance", R>;
  getTenantOsPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantOsPolicy", "tenantId">,
  ) => ServiceEffect<"getTenantOsPolicy", R>;
  getWindowsUpdatePolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getWindowsUpdatePolicy", "tenantId">,
  ) => ServiceEffect<"getWindowsUpdatePolicy", R>;
  getTenantOverview: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantOverview", "tenantId">,
  ) => ServiceEffect<"getTenantOverview", R>;
  getTenantOwnershipTransfer: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantOwnershipTransfer", "tenantId">,
  ) => ServiceEffect<"getTenantOwnershipTransfer", R>;
  getTenantScepCa: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantScepCa", "tenantId">,
  ) => ServiceEffect<"getTenantScepCa", R>;
  getTenantSecurity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getTenantSecurity", "tenantId">,
  ) => ServiceEffect<"getTenantSecurity", R>;
  getSidebarPreference: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSidebarPreference", "tenantId">,
  ) => ServiceEffect<"getSidebarPreference", R>;
  saveSidebarPreference: (
    request: HttpServerRequest,
    tenantId: ParamOf<"saveSidebarPreference", "tenantId">,
    payload: PayloadOf<"saveSidebarPreference">,
  ) => ServiceEffect<"saveSidebarPreference", R>;
  getUser: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getUser", "tenantId">,
    userId: ParamOf<"getUser", "userId">,
  ) => ServiceEffect<"getUser", R>;
  getVpp: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getVpp", "tenantId">,
  ) => ServiceEffect<"getVpp", R>;
  getWebhookDelivery: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getWebhookDelivery", "tenantId">,
    webhookId: ParamOf<"getWebhookDelivery", "webhookId">,
    deliveryId: ParamOf<"getWebhookDelivery", "deliveryId">,
  ) => ServiceEffect<"getWebhookDelivery", R>;
  importAutopilotDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"importAutopilotDevices", "tenantId">,
    payload: PayloadOf<"importAutopilotDevices">,
  ) => ServiceEffect<"importAutopilotDevices", R>;
  importDeviceAttributes: (
    request: HttpServerRequest,
    tenantId: ParamOf<"importDeviceAttributes", "tenantId">,
    payload: PayloadOf<"importDeviceAttributes">,
  ) => ServiceEffect<"importDeviceAttributes", R>;
  importDevicePreRegistrations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"importDevicePreRegistrations", "tenantId">,
    payload: PayloadOf<"importDevicePreRegistrations">,
  ) => ServiceEffect<"importDevicePreRegistrations", R>;
  importTenant: (
    request: HttpServerRequest,
    payload: PayloadOf<"importTenant">,
  ) => ServiceEffect<"importTenant", R>;
  importTenantCutover: (
    request: HttpServerRequest,
    payload: PayloadOf<"importTenantCutover">,
  ) => ServiceEffect<"importTenantCutover", R>;
  importTenantScepCa: (
    request: HttpServerRequest,
    tenantId: ParamOf<"importTenantScepCa", "tenantId">,
    payload: PayloadOf<"importTenantScepCa">,
  ) => ServiceEffect<"importTenantScepCa", R>;
  installApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"installApplication", "tenantId">,
    id: ParamOf<"installApplication", "id">,
  ) => ServiceEffect<"installApplication", R>;
  installSelfServiceEntryApplication: (
    request: HttpServerRequest,
    tenantSlug: ParamOf<"installSelfServiceEntryApplication", "tenantSlug">,
    id: ParamOf<"installSelfServiceEntryApplication", "id">,
    payload: PayloadOf<"installSelfServiceEntryApplication">,
  ) => ServiceEffect<"installSelfServiceEntryApplication", R>;
  installSelfServiceApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"installSelfServiceApplication", "tenantId">,
    id: ParamOf<"installSelfServiceApplication", "id">,
    payload: PayloadOf<"installSelfServiceApplication">,
  ) => ServiceEffect<"installSelfServiceApplication", R>;
  getSelfServiceAdmin: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSelfServiceAdmin", "tenantId">,
  ) => ServiceEffect<"getSelfServiceAdmin", R>;
  getSelfServiceEntry: (
    request: HttpServerRequest,
    tenantSlug: ParamOf<"getSelfServiceEntry", "tenantSlug">,
  ) => ServiceEffect<"getSelfServiceEntry", R>;
  getSelfServiceEntryApproval: (
    request: HttpServerRequest,
    tenantSlug: ParamOf<"getSelfServiceEntryApproval", "tenantSlug">,
    approvalId: ParamOf<"getSelfServiceEntryApproval", "approvalId">,
  ) => ServiceEffect<"getSelfServiceEntryApproval", R>;
  getSelfServicePortal: (
    request: HttpServerRequest,
    tenantId: ParamOf<"getSelfServicePortal", "tenantId">,
  ) => ServiceEffect<"getSelfServicePortal", R>;
  installVppAsset: (
    request: HttpServerRequest,
    tenantId: ParamOf<"installVppAsset", "tenantId">,
    adamId: ParamOf<"installVppAsset", "adamId">,
    payload: PayloadOf<"installVppAsset">,
  ) => ServiceEffect<"installVppAsset", R>;
  inviteTenantAccount: (
    request: HttpServerRequest,
    tenantId: ParamOf<"inviteTenantAccount", "tenantId">,
    payload: PayloadOf<"inviteTenantAccount">,
  ) => ServiceEffect<"inviteTenantAccount", R>;
  issueFleetMigrationUnenrol: (
    request: HttpServerRequest,
    tenantId: ParamOf<"issueFleetMigrationUnenrol", "tenantId">,
    migrationId: ParamOf<"issueFleetMigrationUnenrol", "migrationId">,
    payload: PayloadOf<"issueFleetMigrationUnenrol">,
  ) => ServiceEffect<"issueFleetMigrationUnenrol", R>;
  linkDirectoryUserSso: (
    request: HttpServerRequest,
    tenantId: ParamOf<"linkDirectoryUserSso", "tenantId">,
    id: ParamOf<"linkDirectoryUserSso", "id">,
  ) => ServiceEffect<"linkDirectoryUserSso", R>;
  listAsmDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listAsmDevices", "tenantId">,
  ) => ServiceEffect<"listAsmDevices", R>;
  listAbmDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listAbmDevices", "tenantId">,
  ) => ServiceEffect<"listAbmDevices", R>;
  listAccountSessions: (request: HttpServerRequest) => ServiceEffect<"listAccountSessions", R>;
  listApiTokens: (request: HttpServerRequest) => ServiceEffect<"listApiTokens", R>;
  listApplications: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listApplications", "tenantId">,
    query?: QueryOf<"listApplications">,
  ) => ServiceEffect<"listApplications", R>;
  listApprovalPolicies: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listApprovalPolicies", "tenantId">,
  ) => ServiceEffect<"listApprovalPolicies", R>;
  listApprovalRequests: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listApprovalRequests", "tenantId">,
    query: QueryOf<"listApprovalRequests">,
  ) => ServiceEffect<"listApprovalRequests", R>;
  listAttributes: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listAttributes", "tenantId">,
  ) => ServiceEffect<"listAttributes", R>;
  listAuditLog: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listAuditLog", "tenantId">,
  ) => ServiceEffect<"listAuditLog", R>;
  listAutopilotDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listAutopilotDevices", "tenantId">,
  ) => ServiceEffect<"listAutopilotDevices", R>;
  listAutopilotProfiles: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listAutopilotProfiles", "tenantId">,
  ) => ServiceEffect<"listAutopilotProfiles", R>;
  listDashboardReportRuns: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDashboardReportRuns", "tenantId">,
    dashboardId: ParamOf<"listDashboardReportRuns", "dashboardId">,
    reportId: ParamOf<"listDashboardReportRuns", "reportId">,
  ) => ServiceEffect<"listDashboardReportRuns", R>;
  listDashboardReports: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDashboardReports", "tenantId">,
    dashboardId: ParamOf<"listDashboardReports", "dashboardId">,
  ) => ServiceEffect<"listDashboardReports", R>;
  listDashboards: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDashboards", "tenantId">,
  ) => ServiceEffect<"listDashboards", R>;
  listDeviceAppleUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceAppleUsers", "tenantId">,
    id: ParamOf<"listDeviceAppleUsers", "id">,
  ) => ServiceEffect<"listDeviceAppleUsers", R>;
  listDeviceApplications: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceApplications", "tenantId">,
    id: ParamOf<"listDeviceApplications", "id">,
  ) => ServiceEffect<"listDeviceApplications", R>;
  listDeviceAttributeCollection: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceAttributeCollection", "tenantId">,
    id: ParamOf<"listDeviceAttributeCollection", "id">,
  ) => ServiceEffect<"listDeviceAttributeCollection", R>;
  listDeviceCommands: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceCommands", "tenantId">,
    id: ParamOf<"listDeviceCommands", "id">,
  ) => ServiceEffect<"listDeviceCommands", R>;
  listDeviceDeclarations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceDeclarations", "tenantId">,
    id: ParamOf<"listDeviceDeclarations", "id">,
  ) => ServiceEffect<"listDeviceDeclarations", R>;
  listDeviceDiagnostics: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceDiagnostics", "tenantId">,
    id: ParamOf<"listDeviceDiagnostics", "id">,
  ) => ServiceEffect<"listDeviceDiagnostics", R>;
  listDevicePreRegistrations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDevicePreRegistrations", "tenantId">,
  ) => ServiceEffect<"listDevicePreRegistrations", R>;
  listDeviceViews: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDeviceViews", "tenantId">,
  ) => ServiceEffect<"listDeviceViews", R>;
  listDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDevices", "tenantId">,
    query?: QueryOf<"listDevices">,
  ) => ServiceEffect<"listDevices", R>;
  listDirectory: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listDirectory", "tenantId">,
    query?: QueryOf<"listDirectory">,
  ) => ServiceEffect<"listDirectory", R>;
  listEnrollmentAttempts: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listEnrollmentAttempts", "tenantId">,
    query?: QueryOf<"listEnrollmentAttempts">,
  ) => ServiceEffect<"listEnrollmentAttempts", R>;
  listEnrollmentQuestions: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listEnrollmentQuestions", "tenantId">,
  ) => ServiceEffect<"listEnrollmentQuestions", R>;
  listEntraDomains: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listEntraDomains", "tenantId">,
  ) => ServiceEffect<"listEntraDomains", R>;
  listFleetMigrations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listFleetMigrations", "tenantId">,
  ) => ServiceEffect<"listFleetMigrations", R>;
  listGroups: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listGroups", "tenantId">,
    query?: QueryOf<"listGroups">,
  ) => ServiceEffect<"listGroups", R>;
  listLoginAttempts: (request: HttpServerRequest) => ServiceEffect<"listLoginAttempts", R>;
  listMcpConnections: (request: HttpServerRequest) => ServiceEffect<"listMcpConnections", R>;
  listPolicies: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listPolicies", "tenantId">,
    query?: QueryOf<"listPolicies">,
  ) => ServiceEffect<"listPolicies", R>;
  listPolicyDeployments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listPolicyDeployments", "tenantId">,
    id: ParamOf<"listPolicyDeployments", "id">,
  ) => ServiceEffect<"listPolicyDeployments", R>;
  listRestrictedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listRestrictedSoftware", "tenantId">,
  ) => ServiceEffect<"listRestrictedSoftware", R>;
  listRestrictedSoftwareViolations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listRestrictedSoftwareViolations", "tenantId">,
    query: QueryOf<"listRestrictedSoftwareViolations">,
  ) => ServiceEffect<"listRestrictedSoftwareViolations", R>;
  listScimTokens: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listScimTokens", "tenantId">,
  ) => ServiceEffect<"listScimTokens", R>;
  listScriptExecutions: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listScriptExecutions", "tenantId">,
    id: ParamOf<"listScriptExecutions", "id">,
    query: QueryOf<"listScriptExecutions">,
  ) => ServiceEffect<"listScriptExecutions", R>;
  listScripts: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listScripts", "tenantId">,
  ) => ServiceEffect<"listScripts", R>;
  listTenantAccounts: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listTenantAccounts", "tenantId">,
  ) => ServiceEffect<"listTenantAccounts", R>;
  listTenantBackups: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listTenantBackups", "tenantId">,
  ) => ServiceEffect<"listTenantBackups", R>;
  listTenantInvitations: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listTenantInvitations", "tenantId">,
    query: QueryOf<"listTenantInvitations">,
  ) => ServiceEffect<"listTenantInvitations", R>;
  listTenantRoles: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listTenantRoles", "tenantId">,
  ) => ServiceEffect<"listTenantRoles", R>;
  listTenants: (request: HttpServerRequest) => ServiceEffect<"listTenants", R>;
  listUserMergeCandidates: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listUserMergeCandidates", "tenantId">,
    userId: ParamOf<"listUserMergeCandidates", "userId">,
  ) => ServiceEffect<"listUserMergeCandidates", R>;
  listUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listUsers", "tenantId">,
    query?: QueryOf<"listUsers">,
  ) => ServiceEffect<"listUsers", R>;
  listVppAssets: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listVppAssets", "tenantId">,
  ) => ServiceEffect<"listVppAssets", R>;
  listVppAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listVppAssignments", "tenantId">,
  ) => ServiceEffect<"listVppAssignments", R>;
  listVppFleet: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listVppFleet", "tenantId">,
    query?: QueryOf<"listVppFleet">,
  ) => ServiceEffect<"listVppFleet", R>;
  listWebhookDeliveries: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listWebhookDeliveries", "tenantId">,
    webhookId: ParamOf<"listWebhookDeliveries", "webhookId">,
    query: QueryOf<"listWebhookDeliveries">,
  ) => ServiceEffect<"listWebhookDeliveries", R>;
  listWebhookEndpoints: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listWebhookEndpoints", "tenantId">,
  ) => ServiceEffect<"listWebhookEndpoints", R>;
  listWindowsFailures: (
    request: HttpServerRequest,
    tenantId: ParamOf<"listWindowsFailures", "tenantId">,
    query?: QueryOf<"listWindowsFailures">,
  ) => ServiceEffect<"listWindowsFailures", R>;
  markFleetMigrationUnenrolled: (
    request: HttpServerRequest,
    tenantId: ParamOf<"markFleetMigrationUnenrolled", "tenantId">,
    migrationId: ParamOf<"markFleetMigrationUnenrolled", "migrationId">,
    entryId: ParamOf<"markFleetMigrationUnenrolled", "entryId">,
  ) => ServiceEffect<"markFleetMigrationUnenrolled", R>;
  me: (request: HttpServerRequest) => ServiceEffect<"me", R>;
  mergeDirectoryUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"mergeDirectoryUsers", "tenantId">,
    userId: ParamOf<"mergeDirectoryUsers", "userId">,
    payload: PayloadOf<"mergeDirectoryUsers">,
  ) => ServiceEffect<"mergeDirectoryUsers", R>;
  previewEntraCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"previewEntraCompliance", "tenantId">,
    query?: QueryOf<"previewEntraCompliance">,
  ) => ServiceEffect<"previewEntraCompliance", R>;
  patchAppleByodConfig: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchAppleByodConfig", "tenantId">,
    payload: PayloadOf<"patchAppleByodConfig">,
  ) => ServiceEffect<"patchAppleByodConfig", R>;
  saveApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"saveApplication", "tenantId">,
    id: ParamOf<"saveApplication", "id">,
    payload: PayloadOf<"saveApplication">,
  ) => ServiceEffect<"saveApplication", R>;
  patchApplicationStorefronts: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchApplicationStorefronts", "tenantId">,
    id: ParamOf<"patchApplicationStorefronts", "id">,
    payload: PayloadOf<"patchApplicationStorefronts">,
  ) => ServiceEffect<"patchApplicationStorefronts", R>;
  patchApprovalPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchApprovalPolicy", "tenantId">,
    policyId: ParamOf<"patchApprovalPolicy", "policyId">,
    payload: PayloadOf<"patchApprovalPolicy">,
  ) => ServiceEffect<"patchApprovalPolicy", R>;
  patchAttribute: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchAttribute", "tenantId">,
    attributeId: ParamOf<"patchAttribute", "attributeId">,
    payload: PayloadOf<"patchAttribute">,
  ) => ServiceEffect<"patchAttribute", R>;
  patchDashboard: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchDashboard", "tenantId">,
    dashboardId: ParamOf<"patchDashboard", "dashboardId">,
    payload: PayloadOf<"patchDashboard">,
  ) => ServiceEffect<"patchDashboard", R>;
  patchDashboardLayout: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchDashboardLayout", "tenantId">,
    dashboardId: ParamOf<"patchDashboardLayout", "dashboardId">,
    payload: PayloadOf<"patchDashboardLayout">,
  ) => ServiceEffect<"patchDashboardLayout", R>;
  patchDashboardReport: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchDashboardReport", "tenantId">,
    dashboardId: ParamOf<"patchDashboardReport", "dashboardId">,
    reportId: ParamOf<"patchDashboardReport", "reportId">,
    payload: PayloadOf<"patchDashboardReport">,
  ) => ServiceEffect<"patchDashboardReport", R>;
  patchDashboardWidget: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchDashboardWidget", "tenantId">,
    dashboardId: ParamOf<"patchDashboardWidget", "dashboardId">,
    widgetId: ParamOf<"patchDashboardWidget", "widgetId">,
    payload: PayloadOf<"patchDashboardWidget">,
  ) => ServiceEffect<"patchDashboardWidget", R>;
  patchDevice: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchDevice", "tenantId">,
    id: ParamOf<"patchDevice", "id">,
    payload: PayloadOf<"patchDevice">,
  ) => ServiceEffect<"patchDevice", R>;
  patchDeviceView: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchDeviceView", "tenantId">,
    viewId: ParamOf<"patchDeviceView", "viewId">,
    payload: PayloadOf<"patchDeviceView">,
  ) => ServiceEffect<"patchDeviceView", R>;
  patchEnrollmentQuestions: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchEnrollmentQuestions", "tenantId">,
    payload: PayloadOf<"patchEnrollmentQuestions">,
  ) => ServiceEffect<"patchEnrollmentQuestions", R>;
  patchEntraCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchEntraCompliance", "tenantId">,
    payload: PayloadOf<"patchEntraCompliance">,
  ) => ServiceEffect<"patchEntraCompliance", R>;
  patchEntraDirectorySync: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchEntraDirectorySync", "tenantId">,
    payload: PayloadOf<"patchEntraDirectorySync">,
  ) => ServiceEffect<"patchEntraDirectorySync", R>;
  patchGoogleDirectorySync: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchGoogleDirectorySync", "tenantId">,
    payload: PayloadOf<"patchGoogleDirectorySync">,
  ) => ServiceEffect<"patchGoogleDirectorySync", R>;
  saveGroup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"saveGroup", "tenantId">,
    id: ParamOf<"saveGroup", "id">,
    payload: PayloadOf<"saveGroup">,
  ) => ServiceEffect<"saveGroup", R>;
  patchPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchPolicy", "tenantId">,
    id: ParamOf<"patchPolicy", "id">,
    payload: PayloadOf<"patchPolicy">,
  ) => ServiceEffect<"patchPolicy", R>;
  patchPolicyAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchPolicyAssignments", "tenantId">,
    id: ParamOf<"patchPolicyAssignments", "id">,
    payload: PayloadOf<"patchPolicyAssignments">,
  ) => ServiceEffect<"patchPolicyAssignments", R>;
  patchRestrictedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchRestrictedSoftware", "tenantId">,
    id: ParamOf<"patchRestrictedSoftware", "id">,
    payload: PayloadOf<"patchRestrictedSoftware">,
  ) => ServiceEffect<"patchRestrictedSoftware", R>;
  patchRestrictedSoftwareAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchRestrictedSoftwareAssignments", "tenantId">,
    id: ParamOf<"patchRestrictedSoftwareAssignments", "id">,
    payload: PayloadOf<"patchRestrictedSoftwareAssignments">,
  ) => ServiceEffect<"patchRestrictedSoftwareAssignments", R>;
  patchScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchScript", "tenantId">,
    id: ParamOf<"patchScript", "id">,
    payload: PayloadOf<"patchScript">,
  ) => ServiceEffect<"patchScript", R>;
  patchScriptAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchScriptAssignments", "tenantId">,
    id: ParamOf<"patchScriptAssignments", "id">,
    payload: PayloadOf<"patchScriptAssignments">,
  ) => ServiceEffect<"patchScriptAssignments", R>;
  patchScriptSettings: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchScriptSettings", "tenantId">,
    payload: PayloadOf<"patchScriptSettings">,
  ) => ServiceEffect<"patchScriptSettings", R>;
  patchSelfServiceApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchSelfServiceApplication", "tenantId">,
    id: ParamOf<"patchSelfServiceApplication", "id">,
    payload: PayloadOf<"patchSelfServiceApplication">,
  ) => ServiceEffect<"patchSelfServiceApplication", R>;
  patchSelfServiceScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchSelfServiceScript", "tenantId">,
    id: ParamOf<"patchSelfServiceScript", "id">,
    payload: PayloadOf<"patchSelfServiceScript">,
  ) => ServiceEffect<"patchSelfServiceScript", R>;
  patchSelfServiceSettings: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchSelfServiceSettings", "tenantId">,
    payload: PayloadOf<"patchSelfServiceSettings">,
  ) => ServiceEffect<"patchSelfServiceSettings", R>;
  patchSsoConfig: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchSsoConfig", "tenantId">,
    payload: PayloadOf<"patchSsoConfig">,
  ) => ServiceEffect<"patchSsoConfig", R>;
  patchUserAppleAccount: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchUserAppleAccount", "tenantId">,
    userId: ParamOf<"patchUserAppleAccount", "userId">,
    payload: PayloadOf<"patchUserAppleAccount">,
  ) => ServiceEffect<"patchUserAppleAccount", R>;
  patchTenant: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenant", "tenantId">,
    payload: PayloadOf<"patchTenant">,
  ) => ServiceEffect<"patchTenant", R>;
  patchTenantAccount: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantAccount", "tenantId">,
    accountId: ParamOf<"patchTenantAccount", "accountId">,
    payload: PayloadOf<"patchTenantAccount">,
  ) => ServiceEffect<"patchTenantAccount", R>;
  patchTenantAccountRoles: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantAccountRoles", "tenantId">,
    payload: PayloadOf<"patchTenantAccountRoles">,
  ) => ServiceEffect<"patchTenantAccountRoles", R>;
  patchTenantAndroid: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantAndroid", "tenantId">,
    payload: PayloadOf<"patchTenantAndroid">,
  ) => ServiceEffect<"patchTenantAndroid", R>;
  patchTenantEnrollment: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantEnrollment", "tenantId">,
    payload: PayloadOf<"patchTenantEnrollment">,
  ) => ServiceEffect<"patchTenantEnrollment", R>;
  patchTenantOnboarding: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantOnboarding", "tenantId">,
    payload: PayloadOf<"patchTenantOnboarding">,
  ) => ServiceEffect<"patchTenantOnboarding", R>;
  patchLicensedSoftware: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchLicensedSoftware", "tenantId">,
    id: ParamOf<"patchLicensedSoftware", "id">,
    payload: PayloadOf<"patchLicensedSoftware">,
  ) => ServiceEffect<"patchLicensedSoftware", R>;
  patchTenantOsPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantOsPolicy", "tenantId">,
    payload: PayloadOf<"patchTenantOsPolicy">,
  ) => ServiceEffect<"patchTenantOsPolicy", R>;
  patchWindowsUpdatePolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchWindowsUpdatePolicy", "tenantId">,
    payload: PayloadOf<"patchWindowsUpdatePolicy">,
  ) => ServiceEffect<"patchWindowsUpdatePolicy", R>;
  patchTenantRole: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantRole", "tenantId">,
    roleId: ParamOf<"patchTenantRole", "roleId">,
    payload: PayloadOf<"patchTenantRole">,
  ) => ServiceEffect<"patchTenantRole", R>;
  patchTenantSecurity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchTenantSecurity", "tenantId">,
    payload: PayloadOf<"patchTenantSecurity">,
  ) => ServiceEffect<"patchTenantSecurity", R>;
  patchWebhookEndpoint: (
    request: HttpServerRequest,
    tenantId: ParamOf<"patchWebhookEndpoint", "tenantId">,
    webhookId: ParamOf<"patchWebhookEndpoint", "webhookId">,
    payload: PayloadOf<"patchWebhookEndpoint">,
  ) => ServiceEffect<"patchWebhookEndpoint", R>;
  pinTenantBackup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"pinTenantBackup", "tenantId">,
    id: ParamOf<"pinTenantBackup", "id">,
  ) => ServiceEffect<"pinTenantBackup", R>;
  previewDirectoryUserMerge: (
    request: HttpServerRequest,
    tenantId: ParamOf<"previewDirectoryUserMerge", "tenantId">,
    userId: ParamOf<"previewDirectoryUserMerge", "userId">,
    payload: PayloadOf<"previewDirectoryUserMerge">,
  ) => ServiceEffect<"previewDirectoryUserMerge", R>;
  previewGroup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"previewGroup", "tenantId">,
    id: ParamOf<"previewGroup", "id">,
  ) => ServiceEffect<"previewGroup", R>;
  previewInvitation: (
    request: HttpServerRequest,
    query: QueryOf<"previewInvitation">,
  ) => ServiceEffect<"previewInvitation", R>;
  previewMobileconfig: (
    request: HttpServerRequest,
    payload: PayloadOf<"previewMobileconfig">,
  ) => ServiceEffect<"previewMobileconfig", R>;
  previewTenantBackupRestore: (
    request: HttpServerRequest,
    tenantId: ParamOf<"previewTenantBackupRestore", "tenantId">,
    payload: PayloadOf<"previewTenantBackupRestore">,
  ) => ServiceEffect<"previewTenantBackupRestore", R>;
  previewTenantCutover: (
    request: HttpServerRequest,
    payload: PayloadOf<"previewTenantCutover">,
  ) => ServiceEffect<"previewTenantCutover", R>;
  previewTenantOwnershipTransfer: (
    request: HttpServerRequest,
    query: QueryOf<"previewTenantOwnershipTransfer">,
  ) => ServiceEffect<"previewTenantOwnershipTransfer", R>;
  putGoogleDirectoryCredentials: (
    request: HttpServerRequest,
    tenantId: ParamOf<"putGoogleDirectoryCredentials", "tenantId">,
    payload: PayloadOf<"putGoogleDirectoryCredentials">,
  ) => ServiceEffect<"putGoogleDirectoryCredentials", R>;
  queryDashboard: (
    request: HttpServerRequest,
    tenantId: ParamOf<"queryDashboard", "tenantId">,
    payload: PayloadOf<"queryDashboard">,
  ) => ServiceEffect<"queryDashboard", R>;
  queryDashboardBatch: (
    request: HttpServerRequest,
    tenantId: ParamOf<"queryDashboardBatch", "tenantId">,
    payload: PayloadOf<"queryDashboardBatch">,
  ) => ServiceEffect<"queryDashboardBatch", R>;
  recordMcpActivity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"recordMcpActivity", "tenantId">,
    payload: PayloadOf<"recordMcpActivity">,
  ) => ServiceEffect<"recordMcpActivity", R>;
  refreshApplicationStorefronts: (
    request: HttpServerRequest,
    tenantId: ParamOf<"refreshApplicationStorefronts", "tenantId">,
    applicationId: ParamOf<"refreshApplicationStorefronts", "id">,
    payload: PayloadOf<"refreshApplicationStorefronts">,
  ) => ServiceEffect<"refreshApplicationStorefronts", R>;
  refreshEntraDomains: (
    request: HttpServerRequest,
    tenantId: ParamOf<"refreshEntraDomains", "tenantId">,
  ) => ServiceEffect<"refreshEntraDomains", R>;
  rejectApprovalRequest: (
    request: HttpServerRequest,
    tenantId: ParamOf<"rejectApprovalRequest", "tenantId">,
    approvalId: ParamOf<"rejectApprovalRequest", "approvalId">,
    payload: PayloadOf<"rejectApprovalRequest">,
  ) => ServiceEffect<"rejectApprovalRequest", R>;
  releaseVppAsset: (
    request: HttpServerRequest,
    tenantId: ParamOf<"releaseVppAsset", "tenantId">,
    adamId: ParamOf<"releaseVppAsset", "adamId">,
    payload: PayloadOf<"releaseVppAsset">,
  ) => ServiceEffect<"releaseVppAsset", R>;
  releaseVppUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"releaseVppUsers", "tenantId">,
    adamId: ParamOf<"releaseVppUsers", "adamId">,
    payload: PayloadOf<"releaseVppUsers">,
  ) => ServiceEffect<"releaseVppUsers", R>;
  removeAccountPasskey: (
    request: HttpServerRequest,
    credentialId: ParamOf<"removeAccountPasskey", "credentialId">,
  ) => ServiceEffect<"removeAccountPasskey", R>;
  removeTenantAccount: (
    request: HttpServerRequest,
    tenantId: ParamOf<"removeTenantAccount", "tenantId">,
    accountId: ParamOf<"removeTenantAccount", "accountId">,
  ) => ServiceEffect<"removeTenantAccount", R>;
  replayWebhookDelivery: (
    request: HttpServerRequest,
    tenantId: ParamOf<"replayWebhookDelivery", "tenantId">,
    webhookId: ParamOf<"replayWebhookDelivery", "webhookId">,
    deliveryId: ParamOf<"replayWebhookDelivery", "deliveryId">,
  ) => ServiceEffect<"replayWebhookDelivery", R>;
  reportRestrictedSoftwareAgentResult: (
    request: HttpServerRequest,
    payload: PayloadOf<"reportRestrictedSoftwareAgentResult">,
  ) => ServiceEffect<"reportRestrictedSoftwareAgentResult", R>;
  reportApplicationUsage: (
    request: HttpServerRequest,
    payload: PayloadOf<"reportApplicationUsage">,
  ) => ServiceEffect<"reportApplicationUsage", R>;
  reportScriptAgentResult: (
    request: HttpServerRequest,
    payload: PayloadOf<"reportScriptAgentResult">,
  ) => ServiceEffect<"reportScriptAgentResult", R>;
  reportWindowsActivation: (
    request: HttpServerRequest,
    payload: PayloadOf<"reportWindowsActivation">,
  ) => ServiceEffect<"reportWindowsActivation", R>;
  reportWindowsAgentAppResult: (
    request: HttpServerRequest,
    payload: PayloadOf<"reportWindowsAgentAppResult">,
  ) => ServiceEffect<"reportWindowsAgentAppResult", R>;
  requestAccountRecovery: (
    request: HttpServerRequest,
    payload: PayloadOf<"requestAccountRecovery">,
  ) => ServiceEffect<"requestAccountRecovery", R>;
  requestEmailChange: (
    request: HttpServerRequest,
    payload: PayloadOf<"requestEmailChange">,
  ) => ServiceEffect<"requestEmailChange", R>;
  requestEmailVerification: (
    request: HttpServerRequest,
  ) => ServiceEffect<"requestEmailVerification", R>;
  requestRegistrationCode: (
    request: HttpServerRequest,
    payload: PayloadOf<"requestRegistrationCode">,
  ) => ServiceEffect<"requestRegistrationCode", R>;
  requestTenantOwnershipTransfer: (
    request: HttpServerRequest,
    tenantId: ParamOf<"requestTenantOwnershipTransfer", "tenantId">,
    payload: PayloadOf<"requestTenantOwnershipTransfer">,
  ) => ServiceEffect<"requestTenantOwnershipTransfer", R>;
  resendTenantInvitation: (
    request: HttpServerRequest,
    tenantId: ParamOf<"resendTenantInvitation", "tenantId">,
    invitationId: ParamOf<"resendTenantInvitation", "invitationId">,
  ) => ServiceEffect<"resendTenantInvitation", R>;
  resetTenantEnrollment: (
    request: HttpServerRequest,
    tenantId: ParamOf<"resetTenantEnrollment", "tenantId">,
  ) => ServiceEffect<"resetTenantEnrollment", R>;
  restoreTenantBackup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"restoreTenantBackup", "tenantId">,
    id: ParamOf<"restoreTenantBackup", "id">,
    payload: PayloadOf<"restoreTenantBackup">,
  ) => ServiceEffect<"restoreTenantBackup", R>;
  restoreTenantBackupFromUpload: (
    request: HttpServerRequest,
    tenantId: ParamOf<"restoreTenantBackupFromUpload", "tenantId">,
    payload: PayloadOf<"restoreTenantBackupFromUpload">,
  ) => ServiceEffect<"restoreTenantBackupFromUpload", R>;
  revealDeviceBitlockerKey: (
    request: HttpServerRequest,
    tenantId: ParamOf<"revealDeviceBitlockerKey", "tenantId">,
    id: ParamOf<"revealDeviceBitlockerKey", "id">,
    keyId: ParamOf<"revealDeviceBitlockerKey", "keyId">,
    query: QueryOf<"revealDeviceBitlockerKey">,
  ) => ServiceEffect<"revealDeviceBitlockerKey", R>;
  revokeAccountSession: (
    request: HttpServerRequest,
    sessionId: ParamOf<"revokeAccountSession", "sessionId">,
  ) => ServiceEffect<"revokeAccountSession", R>;
  revokeAllAccountSessions: (
    request: HttpServerRequest,
  ) => ServiceEffect<"revokeAllAccountSessions", R>;
  revokeApiToken: (
    request: HttpServerRequest,
    tokenId: ParamOf<"revokeApiToken", "tokenId">,
  ) => ServiceEffect<"revokeApiToken", R>;
  revokeDeviceIdentity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"revokeDeviceIdentity", "tenantId">,
    id: ParamOf<"revokeDeviceIdentity", "id">,
  ) => ServiceEffect<"revokeDeviceIdentity", R>;
  revokeMcpConnection: (
    request: HttpServerRequest,
    connectionId: ParamOf<"revokeMcpConnection", "connectionId">,
  ) => ServiceEffect<"revokeMcpConnection", R>;
  revokeScimToken: (
    request: HttpServerRequest,
    tenantId: ParamOf<"revokeScimToken", "tenantId">,
    tokenId: ParamOf<"revokeScimToken", "tokenId">,
  ) => ServiceEffect<"revokeScimToken", R>;
  rollbackPolicy: (
    request: HttpServerRequest,
    tenantId: ParamOf<"rollbackPolicy", "tenantId">,
    id: ParamOf<"rollbackPolicy", "id">,
    deploymentId: ParamOf<"rollbackPolicy", "deploymentId">,
  ) => ServiceEffect<"rollbackPolicy", R>;
  rotateTenantScepCa: (
    request: HttpServerRequest,
    tenantId: ParamOf<"rotateTenantScepCa", "tenantId">,
  ) => ServiceEffect<"rotateTenantScepCa", R>;
  rotateWebhookSecret: (
    request: HttpServerRequest,
    tenantId: ParamOf<"rotateWebhookSecret", "tenantId">,
    webhookId: ParamOf<"rotateWebhookSecret", "webhookId">,
  ) => ServiceEffect<"rotateWebhookSecret", R>;
  runScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"runScript", "tenantId">,
    id: ParamOf<"runScript", "id">,
    payload: PayloadOf<"runScript">,
  ) => ServiceEffect<"runScript", R>;
  runSelfServiceEntryScript: (
    request: HttpServerRequest,
    tenantSlug: ParamOf<"runSelfServiceEntryScript", "tenantSlug">,
    id: ParamOf<"runSelfServiceEntryScript", "id">,
    payload: PayloadOf<"runSelfServiceEntryScript">,
  ) => ServiceEffect<"runSelfServiceEntryScript", R>;
  runSelfServiceScript: (
    request: HttpServerRequest,
    tenantId: ParamOf<"runSelfServiceScript", "tenantId">,
    id: ParamOf<"runSelfServiceScript", "id">,
    payload: PayloadOf<"runSelfServiceScript">,
  ) => ServiceEffect<"runSelfServiceScript", R>;
  runTenantBackup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"runTenantBackup", "tenantId">,
  ) => ServiceEffect<"runTenantBackup", R>;
  search: (
    request: HttpServerRequest,
    tenantId: ParamOf<"search", "tenantId">,
    query: QueryOf<"search">,
  ) => ServiceEffect<"search", R>;
  searchAccountAuditLog: (
    request: HttpServerRequest,
    query: QueryOf<"searchAccountAuditLog">,
  ) => ServiceEffect<"searchAccountAuditLog", R>;
  searchApplications: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchApplications", "tenantId">,
    query: QueryOf<"searchApplications">,
  ) => ServiceEffect<"searchApplications", R>;
  searchAuditLog: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchAuditLog", "tenantId">,
    query: QueryOf<"searchAuditLog">,
  ) => ServiceEffect<"searchAuditLog", R>;
  searchDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchDevices", "tenantId">,
    query: QueryOf<"searchDevices">,
  ) => ServiceEffect<"searchDevices", R>;
  searchDirectoryGroups: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchDirectoryGroups", "tenantId">,
    query: QueryOf<"searchDirectoryGroups">,
  ) => ServiceEffect<"searchDirectoryGroups", R>;
  searchGroups: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchGroups", "tenantId">,
    query: QueryOf<"searchGroups">,
  ) => ServiceEffect<"searchGroups", R>;
  searchPolicies: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchPolicies", "tenantId">,
    query: QueryOf<"searchPolicies">,
  ) => ServiceEffect<"searchPolicies", R>;
  searchSoftwareCatalogue: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchSoftwareCatalogue", "tenantId">,
    query: QueryOf<"searchSoftwareCatalogue">,
  ) => ServiceEffect<"searchSoftwareCatalogue", R>;
  searchUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"searchUsers", "tenantId">,
    query: QueryOf<"searchUsers">,
  ) => ServiceEffect<"searchUsers", R>;
  sendDashboardReport: (
    request: HttpServerRequest,
    tenantId: ParamOf<"sendDashboardReport", "tenantId">,
    dashboardId: ParamOf<"sendDashboardReport", "dashboardId">,
    reportId: ParamOf<"sendDashboardReport", "reportId">,
  ) => ServiceEffect<"sendDashboardReport", R>;
  setDefaultDeviceView: (
    request: HttpServerRequest,
    tenantId: ParamOf<"setDefaultDeviceView", "tenantId">,
    payload: PayloadOf<"setDefaultDeviceView">,
  ) => ServiceEffect<"setDefaultDeviceView", R>;
  setDeviceAttributes: (
    request: HttpServerRequest,
    tenantId: ParamOf<"setDeviceAttributes", "tenantId">,
    id: ParamOf<"setDeviceAttributes", "id">,
    payload: PayloadOf<"setDeviceAttributes">,
  ) => ServiceEffect<"setDeviceAttributes", R>;
  setDeviceUsers: (
    request: HttpServerRequest,
    tenantId: ParamOf<"setDeviceUsers", "tenantId">,
    id: ParamOf<"setDeviceUsers", "id">,
    payload: PayloadOf<"setDeviceUsers">,
  ) => ServiceEffect<"setDeviceUsers", R>;
  stepUpMethods: (request: HttpServerRequest) => ServiceEffect<"stepUpMethods", R>;
  stepUpTotp: (
    request: HttpServerRequest,
    payload: PayloadOf<"stepUpTotp">,
  ) => ServiceEffect<"stepUpTotp", R>;
  storageUsage: (
    request: HttpServerRequest,
    tenantId: ParamOf<"storageUsage", "tenantId">,
    query: QueryOf<"storageUsage">,
  ) => ServiceEffect<"storageUsage", R>;
  submitEnrollmentAnswers: (
    id: ParamOf<"submitEnrollmentAnswers", "id">,
    payload: PayloadOf<"submitEnrollmentAnswers">,
    options?: { readonly headers?: Readonly<Record<string, string | undefined>> },
  ) => ServiceEffect<"submitEnrollmentAnswers", R>;
  syncAsmDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncAsmDevices", "tenantId">,
  ) => ServiceEffect<"syncAsmDevices", R>;
  syncAsmRoster: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncAsmRoster", "tenantId">,
  ) => ServiceEffect<"syncAsmRoster", R>;
  syncAppleBusinessManager: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncAppleBusinessManager", "tenantId">,
  ) => ServiceEffect<"syncAppleBusinessManager", R>;
  syncAutopilotDevices: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncAutopilotDevices", "tenantId">,
  ) => ServiceEffect<"syncAutopilotDevices", R>;
  syncEntraCompliance: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncEntraCompliance", "tenantId">,
  ) => ServiceEffect<"syncEntraCompliance", R>;
  syncEntraDirectory: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncEntraDirectory", "tenantId">,
  ) => ServiceEffect<"syncEntraDirectory", R>;
  syncGoogleDirectory: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncGoogleDirectory", "tenantId">,
  ) => ServiceEffect<"syncGoogleDirectory", R>;
  syncGroups: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncGroups", "tenantId">,
    payload: PayloadOf<"syncGroups">,
  ) => ServiceEffect<"syncGroups", R>;
  syncPolicies: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncPolicies", "tenantId">,
    payload: PayloadOf<"syncPolicies">,
  ) => ServiceEffect<"syncPolicies", R>;
  syncScriptAgent: (request: HttpServerRequest) => ServiceEffect<"syncScriptAgent", R>;
  syncWindowsAgentApps: (request: HttpServerRequest) => ServiceEffect<"syncWindowsAgentApps", R>;
  syncTenantAndroid: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncTenantAndroid", "tenantId">,
  ) => ServiceEffect<"syncTenantAndroid", R>;
  syncVpp: (
    request: HttpServerRequest,
    tenantId: ParamOf<"syncVpp", "tenantId">,
  ) => ServiceEffect<"syncVpp", R>;
  testAppleByodConfig: (
    request: HttpServerRequest,
    tenantId: ParamOf<"testAppleByodConfig", "tenantId">,
    payload: PayloadOf<"testAppleByodConfig">,
  ) => ServiceEffect<"testAppleByodConfig", R>;
  testWebhookEndpoint: (
    request: HttpServerRequest,
    tenantId: ParamOf<"testWebhookEndpoint", "tenantId">,
    webhookId: ParamOf<"testWebhookEndpoint", "webhookId">,
  ) => ServiceEffect<"testWebhookEndpoint", R>;
  unbindAppleUserIdentity: (
    request: HttpServerRequest,
    tenantId: ParamOf<"unbindAppleUserIdentity", "tenantId">,
    id: ParamOf<"unbindAppleUserIdentity", "id">,
    userId: ParamOf<"unbindAppleUserIdentity", "userId">,
  ) => ServiceEffect<"unbindAppleUserIdentity", R>;
  uninstallApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uninstallApplication", "tenantId">,
    id: ParamOf<"uninstallApplication", "id">,
  ) => ServiceEffect<"uninstallApplication", R>;
  unlinkApplicationAssignments: (
    request: HttpServerRequest,
    tenantId: ParamOf<"unlinkApplicationAssignments", "tenantId">,
    id: ParamOf<"unlinkApplicationAssignments", "id">,
    payload: PayloadOf<"unlinkApplicationAssignments">,
  ) => ServiceEffect<"unlinkApplicationAssignments", R>;
  unpinTenantBackup: (
    request: HttpServerRequest,
    tenantId: ParamOf<"unpinTenantBackup", "tenantId">,
    id: ParamOf<"unpinTenantBackup", "id">,
  ) => ServiceEffect<"unpinTenantBackup", R>;
  updateAutopilotProfile: (
    request: HttpServerRequest,
    tenantId: ParamOf<"updateAutopilotProfile", "tenantId">,
    profileId: ParamOf<"updateAutopilotProfile", "profileId">,
    payload: PayloadOf<"updateAutopilotProfile">,
  ) => ServiceEffect<"updateAutopilotProfile", R>;
  updateMe: (
    request: HttpServerRequest,
    payload: PayloadOf<"updateMe">,
  ) => ServiceEffect<"updateMe", R>;
  uploadApns: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadApns", "tenantId">,
    payload: PayloadOf<"uploadApns">,
  ) => ServiceEffect<"uploadApns", R>;
  updateAsmEducationSettings: (
    request: HttpServerRequest,
    tenantId: ParamOf<"updateAsmEducationSettings", "tenantId">,
    payload: PayloadOf<"updateAsmEducationSettings">,
  ) => ServiceEffect<"updateAsmEducationSettings", R>;
  uploadAsmApiCredential: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadAsmApiCredential", "tenantId">,
    payload: PayloadOf<"uploadAsmApiCredential">,
  ) => ServiceEffect<"uploadAsmApiCredential", R>;
  uploadAsmRosterCredential: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadAsmRosterCredential", "tenantId">,
    payload: PayloadOf<"uploadAsmRosterCredential">,
  ) => ServiceEffect<"uploadAsmRosterCredential", R>;
  uploadAppleBusinessManagerToken: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadAppleBusinessManagerToken", "tenantId">,
    payload: PayloadOf<"uploadAppleBusinessManagerToken">,
  ) => ServiceEffect<"uploadAppleBusinessManagerToken", R>;
  uploadAppleFdeEscrowKey: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadAppleFdeEscrowKey", "tenantId">,
    payload: PayloadOf<"uploadAppleFdeEscrowKey">,
  ) => ServiceEffect<"uploadAppleFdeEscrowKey", R>;
  uploadApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadApplication", "tenantId">,
    id: ParamOf<"uploadApplication", "id">,
    payload: PayloadOf<"uploadApplication">,
  ) => ServiceEffect<"uploadApplication", R>;
  uploadApplicationInstaller: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadApplicationInstaller", "tenantId">,
    id: ParamOf<"uploadApplicationInstaller", "id">,
    installerId: ParamOf<"uploadApplicationInstaller", "installerId">,
    payload: PayloadOf<"uploadApplicationInstaller">,
  ) => ServiceEffect<"uploadApplicationInstaller", R>;
  uploadPolicyApplication: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadPolicyApplication", "tenantId">,
    id: ParamOf<"uploadPolicyApplication", "id">,
    payload: PayloadOf<"uploadPolicyApplication">,
  ) => ServiceEffect<"uploadPolicyApplication", R>;
  uploadVppToken: (
    request: HttpServerRequest,
    tenantId: ParamOf<"uploadVppToken", "tenantId">,
    payload: PayloadOf<"uploadVppToken">,
  ) => ServiceEffect<"uploadVppToken", R>;
  uploadWindowsDiagnostics: (
    request: HttpServerRequest | Request,
  ) => Effect.Effect<{ readonly status: number; readonly body: unknown }, never, R>;
  verifyAccountRecovery: (
    request: HttpServerRequest,
    payload: PayloadOf<"verifyAccountRecovery">,
  ) => ServiceEffect<"verifyAccountRecovery", R>;
  verifyEmail: (
    request: HttpServerRequest,
    payload: PayloadOf<"verifyEmail">,
  ) => ServiceEffect<"verifyEmail", R>;
  verifyEmailChange: (
    request: HttpServerRequest,
    payload: PayloadOf<"verifyEmailChange">,
  ) => ServiceEffect<"verifyEmailChange", R>;
  verifyRegistrationCode: (
    request: HttpServerRequest,
    payload: PayloadOf<"verifyRegistrationCode">,
  ) => ServiceEffect<"verifyRegistrationCode", R>;
};

/**
 * Methods whose service result is an internal shape that the handler encodes
 * or reshapes before the endpoint responds (for example a structured export
 * that becomes a text body, or a row object whose branded ids the schema
 * encoder normalises). The endpoint success type is the wire shape, not this
 * intermediate value: the implementation literal is not constrained on these
 * results, and the factory boundary narrows them to the wire type.
 */
const UNCHECKED_SERVICE_RESULT_METHODS = [
  // Auth service results are `Schema.Json`: the auth contract owns their
  // concrete wire schemas, so the enterprise implementation cannot be checked
  // against the endpoint schema here.
  "beginStepUpPasskey",
  "cancelEmailChange",
  "completeStepUpPasskey",
  "createApiToken",
  "listApiTokens",
  "listMcpConnections",
  "requestEmailChange",
  "requestEmailVerification",
  "revokeApiToken",
  "revokeMcpConnection",
  "stepUpTotp",
  "verifyEmail",
  "verifyEmailChange",
  // Dashboard rows/widgets carry internal config and optional fields that the
  // handler normalises into the wire schema.
  "createDashboardWidget",
  "getDashboard",
  "listDashboards",
  "patchDashboardWidget",
  // Webhook rows expose stored strings/optional columns; the handler maps them
  // onto the endpoint's literal unions.
  "createWebhookEndpoint",
  "listWebhookEndpoints",
  "patchWebhookEndpoint",
  // Backup rows expose stored status/trigger strings rather than the wire
  // literal unions.
  "listTenantBackups",
  "pinTenantBackup",
  "runTenantBackup",
  "unpinTenantBackup",
  // Internal tenant/device/enrollment reads return rows with branded ids,
  // joined optional fields, or account-audit rows whose category/actor columns
  // are stored as strings.
  "getDeviceEffectivePolicy",
  "getTenant",
  "getTenantInvitationOptions",
  "listLoginAttempts",
  "listTenantInvitations",
  "previewGroup",
  "reportScriptAgentResult",
  "searchAccountAuditLog",
] as const satisfies ReadonlyArray<keyof EnterpriseServiceContract<never>>;

type UncheckedServiceResultMethod = (typeof UNCHECKED_SERVICE_RESULT_METHODS)[number];

/**
 * Success-checked view used to type the monolithic implementation.
 *
 * The result target is the endpoint's success type with branded ids widened,
 * because the service returns internal rows while the handler encodes the wire
 * response. Methods whose intermediate value is genuinely different are listed
 * in `UNCHECKED_SERVICE_RESULT_METHODS`.
 *
 * The failure channel is `unknown`: drizzle's effect driver types every query
 * as `Effect<A, unknown>`, so the compiler cannot prove a method only fails
 * with `ErrorOf<Id>`. At runtime `mapServiceErrors` re-fails modelled tagged
 * errors unchanged and converts everything else to `EnterpriseInternal`; a
 * modelled error that clients should see must therefore be declared on the
 * endpoint's `error` schema.
 */
export type EnterpriseServiceResults<R> = {
  [K in keyof EnterpriseServiceContract<R>]: EnterpriseServiceContract<R>[K] extends (
    ...args: infer P
  ) => Effect.Effect<infer A, unknown, unknown>
    ? (
        ...args: P
      ) => Effect.Effect<K extends UncheckedServiceResultMethod ? unknown : Widen<A>, unknown, R>
    : never;
};

/**
 * Factory-facing view used by tests and direct callers: ids are plain strings
 * (the branded types protect the HTTP contract) while the method names,
 * arity and payload shapes stay checked.
 */
export type EnterpriseServiceFactoryContract<R> = {
  [K in keyof EnterpriseServiceContract<R>]: EnterpriseServiceContract<R>[K] extends (
    ...args: infer P
  ) => infer Result
    ? (...args: WidenTuple<P>) => Result
    : never;
};

type ContractKeys = keyof EnterpriseServiceContract<never>;

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

type Expect<T extends true> = T;

/** The contract and the served method union must name exactly the same methods. */
export type EnterpriseServiceContractIsExhaustive = Expect<
  Equal<ContractKeys, EnterpriseServiceMethod>
>;

/** A misspelled success override would silently disable result checking. */
export type ServiceSuccessOverridesAreValid = Expect<
  Equal<UnexpectedServiceSuccessOverrides, never>
>;
