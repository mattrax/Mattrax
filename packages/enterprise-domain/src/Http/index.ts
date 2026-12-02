import type { Effect } from "effect";
import { HttpApi } from "effect/http-api";
import { HttpApiClient } from "effect/http-api";
import type { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import type { HttpClient } from "effect/http";
import { AuthContract } from "@yielded/auth";

import { AuthApi } from "../auth.js";

import { enterpriseAccountApi } from "./AccountApi.js";
import { enterpriseAdeApi } from "./AdeApi.js";
import { enterpriseAttributeApi } from "./AttributeApi.js";
import { enterpriseApi } from "./EnterpriseApi.js";
import { enterpriseSchoolApi } from "./SchoolApi.js";

import { enterpriseApplicationApi } from "./ApplicationApi.js";
import { enterpriseCutoverApi } from "./CutoverApi.js";
import { enterpriseDashboardApi } from "./DashboardApi.js";
import { enterpriseVppUserApi } from "./VppUserApi.js";
import { enterpriseWatchApi } from "./WatchApi.js";
import { enterpriseDeviceViewApi } from "./DeviceViewApi.js";
import { enterpriseDeviceHandoverApi } from "./DeviceHandoverApi.js";
import { enterpriseGroupApi } from "./GroupApi.js";
import { enterpriseIdentityApi } from "./IdentityApi.js";
import { enterpriseOnboardingApi } from "./OnboardingApi.js";
import { enterpriseUserApi } from "./UserApi.js";
import { enterpriseSoftwareUpdateApi } from "./SoftwareUpdateApi.js";
import { enterpriseOsPolicyApi } from "./OsPolicyApi.js";
import { patchPolicyApi } from "./PatchPolicyApi.js";
import { enterpriseListApi } from "./ListApi.js";
import { enterpriseSoftwareCatalogueApi } from "./SoftwareCatalogueApi.js";
import { enterpriseApprovalApi } from "./ApprovalApi.js";
import { enterpriseJobApi } from "./JobApi.js";
import { enterpriseWindowsApi } from "./WindowsApi.js";
import { fleetMigrationApi } from "./MigrationApi.js";
import { restrictedSoftwareAgentApi, restrictedSoftwareApi } from "./RestrictedSoftwareApi.js";
import { scriptAgentApi, scriptApi } from "./ScriptApi.js";
import { securityApi, securityIngestApi } from "./SecurityApi.js";
import { enterpriseSelfServiceApi, enterpriseSelfServiceEntryApi } from "./SelfServiceApi.js";
import { applicationUsageAgentApi, softwareComplianceApi } from "./SoftwareComplianceApi.js";

export * from "./AccountApi.js";

export * from "./AdeApi.js";

export * from "./AttributeApi.js";

export * from "./EnterpriseApi.js";

export * from "./ApplicationApi.js";

export * from "./CutoverApi.js";

export * from "./DashboardApi.js";

export * from "./DeviceViewApi.js";

export * from "./DeviceHandoverApi.js";

export * from "./GroupApi.js";

export * from "./IdentityApi.js";

export * from "./OnboardingApi.js";

export * from "./UserApi.js";

export * from "./SoftwareUpdateApi.js";

export * from "./OsPolicyApi.js";

export * from "./SchoolApi.js";

export * from "./ListApi.js";

export * from "./SoftwareCatalogueApi.js";

export * from "./WindowsApi.js";

export * from "./Params.js";

export * from "./ScriptApi.js";

export * from "./SelfServiceApi.js";

export * from "./RestrictedSoftwareApi.js";

export * from "./SecurityApi.js";
export * from "./PatchPolicyApi.js";

export * from "./SoftwareComplianceApi.js";

export * from "./MigrationApi.js";

export * from "./ApprovalApi.js";

export * from "./JobApi.js";

export * from "./VppUserApi.js";
export * from "./WatchApi.js";

export const enterpriseHttpApi: HttpApi.HttpApi<
  "MattraxEnterprise",
  | typeof enterpriseAccountApi
  | typeof enterpriseApi
  | typeof enterpriseApplicationApi
  | typeof enterpriseCutoverApi
  | typeof enterpriseGroupApi
  | typeof enterpriseAdeApi
  | typeof enterpriseAttributeApi
  | typeof enterpriseDashboardApi
  | typeof enterpriseDeviceViewApi
  | typeof enterpriseDeviceHandoverApi
  | typeof enterpriseIdentityApi
  | typeof enterpriseOnboardingApi
  | typeof enterpriseUserApi
  | typeof enterpriseSoftwareUpdateApi
  | typeof enterpriseOsPolicyApi
  | typeof enterpriseListApi
  | typeof enterpriseSoftwareCatalogueApi
  | typeof enterpriseWindowsApi
  | typeof enterpriseApprovalApi
  | typeof softwareComplianceApi
  | typeof enterpriseJobApi
  | typeof enterpriseSchoolApi
  | typeof enterpriseSelfServiceApi
  | typeof enterpriseSelfServiceEntryApi
  | typeof enterpriseVppUserApi
  | typeof enterpriseWatchApi
> = HttpApi.make("MattraxEnterprise")
  .add(enterpriseAccountApi)
  .add(enterpriseApi)
  .add(enterpriseApplicationApi)
  .add(enterpriseCutoverApi)
  .add(enterpriseGroupApi)
  .add(enterpriseAdeApi)
  .add(enterpriseAttributeApi)
  .add(enterpriseDashboardApi)
  .add(enterpriseDeviceViewApi)
  .add(enterpriseDeviceHandoverApi)
  .add(enterpriseIdentityApi)
  .add(enterpriseOnboardingApi)
  .add(enterpriseUserApi)
  .add(enterpriseSoftwareUpdateApi)
  .add(enterpriseOsPolicyApi)
  .add(enterpriseListApi)
  .add(enterpriseSoftwareCatalogueApi)
  .add(enterpriseWindowsApi)
  .add(enterpriseApprovalApi)
  .add(softwareComplianceApi)
  .add(enterpriseJobApi)
  .add(enterpriseSchoolApi)
  .add(enterpriseSelfServiceApi)
  .add(enterpriseSelfServiceEntryApi)
  .add(enterpriseVppUserApi)
  .add(enterpriseWatchApi);

const authHttpGroup = AuthContract.httpGroup(AuthApi);

type EnterpriseHttpApiGroups =
  typeof enterpriseHttpApi extends HttpApi.HttpApi<string, infer Groups> ? Groups : never;

/**
 * The complete REST contract served by the Cloud API.
 *
 * `apps/cloud` adds only `AppleDM`, whose routes are excluded from the OpenAPI
 * document, so this value is also the source of the generated API reference.
 * Keep every REST group in this composition (rather than in a caller) so the
 * served document and the reference cannot drift apart.
 *
 * The explicit annotation keeps the composed generic type out of the emitted
 * declaration; inference alone exceeds TypeScript's serialisation limit.
 */
export const enterpriseApiRoot: HttpApi.HttpApi<
  "Mattrax",
  | EnterpriseHttpApiGroups
  | typeof fleetMigrationApi
  | typeof scriptApi
  | typeof scriptAgentApi
  | typeof restrictedSoftwareApi
  | typeof restrictedSoftwareAgentApi
  | typeof securityApi
  | typeof securityIngestApi
  | typeof patchPolicyApi
  | typeof applicationUsageAgentApi
  | typeof authHttpGroup
> = HttpApi.make("Mattrax")
  .addHttpApi(enterpriseHttpApi)
  .add(
    fleetMigrationApi,
    scriptApi,
    scriptAgentApi,
    restrictedSoftwareApi,
    restrictedSoftwareAgentApi,
    securityApi,
    securityIngestApi,
    patchPolicyApi,
    applicationUsageAgentApi,
  )
  .add(authHttpGroup);

type EnterpriseApiRootGroups =
  typeof enterpriseApiRoot extends HttpApi.HttpApi<string, infer Groups> ? Groups : never;

/**
 * Endpoint identifiers contributed by groups whose endpoint map has literal
 * keys.
 *
 * The auth group is excluded: the auth contract types its actions as
 * `Record<string, AnyAuthAction>`, so its endpoint map is string-keyed and would
 * widen the whole union to `string`. {@link AUTH_API_METHODS} carries those
 * identifiers instead, and the dispatch test keeps the list equal to the group
 * the server actually mounts.
 */
type ContractEndpointIdentifiers<Group> = Group extends unknown
  ? string extends HttpApiEndpoint.Identifier<HttpApiGroup.Endpoints<Group>>
    ? never
    : HttpApiEndpoint.Identifier<HttpApiGroup.Endpoints<Group>>
  : never;

/**
 * Auth operations. The auth library cannot expose their identifiers as literals
 * (see {@link ContractEndpointIdentifiers}), so they are enumerated here. A
 * missing name removes the operation from {@link EnterpriseApiMethod}, which
 * makes the dispatch descriptor table fail to compile.
 */
export const AUTH_API_METHODS = [
  "beginPasskeyEnrollment",
  "beginPasskeyPending",
  "beginPasskeyRegistration",
  "beginPasskeySignIn",
  "beginPasskeyStepUp",
  "beginTotpEnrollment",
  "completePasskeyEnrollment",
  "completePasskeyPending",
  "completePasskeyRegistration",
  "completePasskeySignIn",
  "completePasskeyStepUp",
  "confirmTotpEnrollment",
  "disableTotp",
  "getSession",
  "listPasskeys",
  "recoverTotpPending",
  "recoverySignIn",
  "regenerateTotpRecoveryCodes",
  "renamePasskey",
  "renewSession",
  "requireSession",
  "signOut",
  "ssoSignIn",
  "verifyTotpPending",
] as const;

/**
 * Every RPC method name the served contract exposes, including the groups only
 * composed into {@link enterpriseApiRoot} (fleet migration, scripts, restricted
 * software and the auth group).
 *
 * Fixed-key catalogues (permission rules, product analytics events) are keyed on
 * this union, so a misspelled or unknown method fails to compile instead of
 * silently falling back.
 */
export type EnterpriseApiMethod =
  | ContractEndpointIdentifiers<EnterpriseApiRootGroups>
  | (typeof AUTH_API_METHODS)[number];

/** The flattened client groups the dashboard can call. */
export type EnterpriseClient = HttpApiClient.Client<typeof enterpriseAccountApi> &
  HttpApiClient.Client<typeof enterpriseApi> &
  HttpApiClient.Client<typeof enterpriseApplicationApi> &
  HttpApiClient.Client<typeof enterpriseCutoverApi> &
  HttpApiClient.Client<typeof enterpriseGroupApi> &
  HttpApiClient.Client<typeof enterpriseAdeApi> &
  HttpApiClient.Client<typeof enterpriseAttributeApi> &
  HttpApiClient.Client<typeof enterpriseDashboardApi> &
  HttpApiClient.Client<typeof enterpriseDeviceViewApi> &
  HttpApiClient.Client<typeof enterpriseDeviceHandoverApi> &
  HttpApiClient.Client<typeof enterpriseIdentityApi> &
  HttpApiClient.Client<typeof enterpriseOnboardingApi> &
  HttpApiClient.Client<typeof enterpriseUserApi> &
  HttpApiClient.Client<typeof enterpriseSoftwareUpdateApi> &
  HttpApiClient.Client<typeof enterpriseOsPolicyApi> &
  HttpApiClient.Client<typeof enterpriseListApi> &
  HttpApiClient.Client<typeof enterpriseSoftwareCatalogueApi> &
  HttpApiClient.Client<typeof enterpriseWindowsApi> &
  HttpApiClient.Client<typeof enterpriseApprovalApi> &
  HttpApiClient.Client<typeof softwareComplianceApi> &
  HttpApiClient.Client<typeof enterpriseJobApi> &
  HttpApiClient.Client<typeof enterpriseSchoolApi> &
  HttpApiClient.Client<typeof enterpriseVppUserApi> &
  HttpApiClient.Client<typeof enterpriseSelfServiceApi> &
  HttpApiClient.Client<typeof enterpriseSelfServiceEntryApi> &
  HttpApiClient.Client<typeof enterpriseWatchApi>;

export type EnterpriseClientOptions = NonNullable<Parameters<typeof HttpApiClient.make>[1]>;

/**
 * Build the browser-safe enterprise client. Declared here so the composed API
 * type never has to be serialised into a `.d.ts`.
 */
export const makeEnterpriseClient = (
  options?: EnterpriseClientOptions,
): Effect.Effect<EnterpriseClient, never, HttpClient.HttpClient> =>
  // SAFETY: `HttpApiClient.make` builds exactly the groups composed above; the
  // assertion names that intersection and removes the generated union.
  HttpApiClient.make(enterpriseHttpApi, options) as Effect.Effect<
    EnterpriseClient,
    never,
    HttpClient.HttpClient
  >;
