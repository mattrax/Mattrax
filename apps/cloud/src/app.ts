import "reflect-metadata";
import {
  Cause,
  Context,
  DateTime,
  Effect,
  Exit,
  Layer,
  Option,
  Predicate,
  Schema,
  Scope,
  Tracer,
} from "effect";
import { HttpApiBuilder, OpenApi } from "effect/http-api";
import { HttpRouter, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http";
import { servedApiRoot } from "./api-root.ts";
import { Http } from "@yielded/auth";
import type { AuthLiveOptions, AuthLiveServices } from "@mattrax/enterprise-backend";
import {
  EnterpriseErrorDiagnostics,
  WINDOWS_DIAGNOSTICS_MAX_BYTES,
  EnterpriseService as EnterpriseServiceTag,
} from "@mattrax/enterprise-domain";
import {
  EnterpriseAnalyticsService,
  EnterpriseService,
  applicationStoreServiceLayer,
  androidRoutes,
  enterpriseAccountHandlers,
  enterpriseApprovalHandlers,
  enterpriseAdeHandlers,
  enterpriseAttributeHandlers,
  enterpriseDashboardHandlers,
  enterpriseVppUserHandlers,
  enterpriseWatchHandlers,
  enterpriseDeviceViewHandlers,
  enterpriseDeviceHandoverHandlers,
  enterpriseGroupHandlers,
  enterpriseHandlers,
  enterpriseSchoolHandlers,
  appleByodRoutes,
  enterpriseApplicationHandlers,
  enterpriseCutoverHandlers,
  enterpriseJobHandlers,
  enterpriseSoftwareUpdateHandlers,
  enterpriseOsPolicyHandlers,
  enterpriseIdentityHandlers,
  enterpriseOnboardingHandlers,
  enterpriseUserHandlers,
  enterpriseListHandlers,
  enterpriseSoftwareCatalogueHandlers,
  enterpriseSelfServiceHandlers,
  enterpriseSelfServiceEntryHandlers,
  enterpriseWindowsHandlers,
  fleetMigrationHandlers,
  mcpOAuthRoutes,
  realtimeRoutes,
  scriptAgentHandlers,
  scriptHandlers,
  patchPolicyHandlers,
  restrictedSoftwareHandlers,
  restrictedSoftwareAgentHandlers,
  securityHandlers,
  securityIngestHandlers,
  softwareComplianceHandlers,
  applicationUsageAgentHandlers,
  scimRoutes,
  ScimMembershipNotifier,
  appleBusinessManager,
} from "@mattrax/enterprise-api";
import {
  DEFAULT_EMAIL_FROM,
  DEFAULT_ONBOARDING_REPLY_TO,
  ONBOARDING_SUPPORT_EMAIL,
  ALL_MAINTENANCE_SWEEPS,
  runEntraConsentCleanupSweep,
  runMaintenanceSweeps,
  runOnboardingEmails,
  runScheduledBackups,
  runTenantJobSweep,
  runScheduledEntraSync,
  runScheduledEntraCompliance,
  runScheduledReports,
  runScheduledGoogleSync,
  loadGoogleDirectoryConfig,
  runWelcomeEmailSweep,
  OnboardingEmailWarnings,
  linkedDeviceIdsForUsers,
  syncAndroidPoliciesForTenant,
  syncDirectoryGroupsForTenant,
  makeApplePush,
  makeVppStore,
  makeAppAuth,
  makeAuthLive,
  makeRecoveryStrategy,
  makeSsoStrategy,
  makeEnterpriseAuthLive,
  sessionCookie,
  billingEntitlementRoutes,
  drainEmailOutbox,
  notifyRestrictedSoftwareViolations,
  notifySecuritySignals,
  refreshCatalogueReleases,
  sendTransactionalEmail,
  loadTrustedScepCaCertificates,
  runServerCertificateCheck,
  SoftwareUpdateCache,
  SoftwareUpdateBackground,
} from "@mattrax/enterprise-backend";
import {
  BillingServiceLive,
  makeApnsIdentityClient,
  makeDeploymentIdentityClient,
  makeRemoteBillingService,
  makeServicesBillingService,
} from "@mattrax/enterprise-billing";
import type { CredentialExpiryNotification } from "@mattrax/enterprise-backend";
import { appleMdmHandlers, appleMdmRoutes } from "@mattrax/dm-apple";
import { windowsMdmRoutes, WindowsMdmServiceLive } from "@mattrax/dm-windows";
import { scepRoutes } from "@mattrax/scep";
import { AppleMdmConfig, AppleMdmServicesLive, AppleMdmTopic } from "@mattrax/dm-apple";
import { ScepService } from "@mattrax/scep";
import { ManagementBackendEnterpriseLive } from "@mattrax/mdm-apple";
import {
  BackgroundDelivery,
  BackgroundDeliveryKeepAlive,
  ScepRepositoryLive,
} from "@mattrax/mdm-core";
import {
  WebhookDestinationCache,
  WebhookDestinationPolicy,
  defaultWebhookDestinationCache,
  makeWebhookDestinationPolicy,
} from "@mattrax/mdm-core";
import type {
  BackgroundDeliveryService,
  WebhookAddressLookup,
  WebhookDestinationPolicyService,
} from "@mattrax/mdm-core";
import { WindowsCheckinPortFromManagementBackend } from "@mattrax/management-backend/windowsCheckinPort";
import { managementWebhookOpenApi } from "@mattrax/management-backend-http";
import {
  Db,
  Env as CoreEnv,
  R2,
  deploymentUsage,
  ensureDeploymentIdentity,
  parsePlanLimits,
  schema,
} from "@mattrax/enterprise-core";
import type { DeploymentIdentityRuntime, EnterpriseDb } from "@mattrax/enterprise-core";
import { ApnsService } from "@mattrax/apns";
import { hostedRelayApns, resolveHostApns } from "./apnsRuntime.js";
import { runScheduledApplePush } from "./scheduledPush.js";
import { MysqlClient } from "@effect/sql-mysql2";
import { decodeDeploymentCredentials } from "@mattrax/google-workspace";
import type { GoogleWorkspaceCredentials } from "@mattrax/google-workspace";
import { env as apiEnv } from "./env.js";
import { apiDocsHtml } from "./apiDocs.js";
import { deviceIdentityHeaders } from "./deviceIdentity.js";
import { parseTrustedPeerAddresses } from "./trustedPeer.js";
import { resolveDeploymentBranding } from "./onboardingBranding.js";
import { metricsResponse, telemetry } from "./telemetry.js";
import { scheduledTriggerFor } from "./scheduledTriggers.js";
import { logBestEffortFailure } from "./bestEffort.js";
import { runScheduledJobs, scheduledRuntimeLayer } from "./scheduledRuntime.js";
import { serverVersion } from "./version.js";
import { createDeploymentUpdateService } from "./deploymentUpdate.js";
import { isHostedDeployment } from "./deploymentMode.js";
import { deploymentUpdateRoutes } from "./deploymentRoutes.js";
import { softwareUpdateRequestService } from "./softwareUpdateRuntime.js";
import { checkDatabaseReady, createReadinessProbes } from "./readinessProbes.js";
import type { ReadinessProbes } from "./readinessProbes.js";
import {
  backgroundDeliveryKeepAlive,
  hostedAndroidManagementOptions,
  hostedAndroidRouteOptions,
  hostedAzureGraphOptions,
  hostedBackgroundDeliveryRuntime,
  loginAttemptBackground,
} from "./runtimeWiring.js";
import type { CloudflareExecutionContext, RuntimeExecutionContext } from "@mattrax/cloud-services";

export type { CloudflareExecutionContext, RuntimeExecutionContext } from "@mattrax/cloud-services";

/**
 * Compile-time proof that the shared platform-context type is exactly the two
 * Workers `ExecutionContext` members the runtime uses.
 */
export type WorkerContextCompatibility = [
  Pick<ExecutionContext, "waitUntil" | "passThroughOnException">,
] extends [CloudflareExecutionContext]
  ? [CloudflareExecutionContext] extends [
      Pick<ExecutionContext, "waitUntil" | "passThroughOnException">,
    ]
    ? true
    : never
  : never;

/** The value form makes the compatibility assertion part of the build. */
export const workerContextCompatibility = true satisfies WorkerContextCompatibility;
import {
  androidDeliveryConfig,
  androidManagementLayer,
  ssoRoutes,
  isDevMailboxEnabled,
  listDevEmails,
  timingSafeStringEqual,
  clientKey,
  errorResponse,
  localConsumer,
  logRequest,
  readErrorTag,
  resolveRequestId,
  tenantIdFromPath,
  withDefaultNoStore,
  withRequestId,
  RateLimiterCloudflare,
  RateLimiterLocal,
  check as checkRateLimit,
  rateLimitBindingsFromEnv,
  rateLimitResponse,
  authEventForRequest,
  authOutcomeFromResponse,
  createRequestAnalytics,
  routeClassForPath,
  shouldLogRequest,
  shouldReportError,
  shouldTrackApiRequest,
  checkReadiness,
  mailerReadiness,
  selectMailer,
  clearsSsrShell,
  withApiSecurityHeaders,
  withClearedSsrShell,
  withSessionPresence,
  loginAttemptObserver,
  LoginAttemptBackground,
  credentialExpiryEmail,
  databaseConfigFromFields,
  mysqlClientOptions,
  servicesUrls,
  AzureOidcLive,
} from "@mattrax/cloud-services";
import type { AnalyticsProperties, RateLimitStore, SendEmail } from "@mattrax/cloud-services";
import { AzureGraphLive } from "@mattrax/azure-graph";
import { AzureGraph } from "@mattrax/azure-graph";
import { AppleMdmTrust, MdmError, parseSubjectDn } from "@mattrax/dm-apple";
import { FetchHttpClient, HttpClient } from "effect/http";

/** One trusted-proxy decision for the limiter, the audit log and MDM scopes. */
const TRUST_PROXY_HEADERS = apiEnv.TRUST_PROXY_HEADERS === "1";

/**
 * The Node/CloudFront boundary extracts the viewer address and marks the
 * request. This process may use that marker as a limiter key; every other
 * deployment keeps the existing forwarded-header policy.
 */
const TRUST_EDGE_ADDRESS = apiEnv.MATTRAX_EDGE === "cloudfront";

/**
 * The release version this process is running. A release image receives the
 * git tag through the build and the environment; a source build reports the
 * workspace package version.
 */
const version = serverVersion(apiEnv.MATTRAX_VERSION);

/**
 * The hosted deployment is identified explicitly rather than inferred from a
 * platform binding, so the self-hosted container can never accidentally claim
 * to be hosted (or the reverse). Hosted deployments hide the update check.
 */
const hostedDeployment = isHostedDeployment(apiEnv);

const deploymentUpdateService = createDeploymentUpdateService({
  current: () => version,
  token: apiEnv.GITHUB_TOKEN,
});

/**
 * Plan limits are deployment configuration, not product pricing. A malformed
 * secret is logged and treated as "unlimited" so a bad deploy cannot crash the
 * Worker or lock customers out.
 */
const planLimits = parsePlanLimits(apiEnv.MATTRAX_PLAN_LIMITS);

for (const warning of planLimits.warnings) console.warn(warning);

/**
 * Apple enrollment profiles carry a one-time bearer challenge. The default
 * lifetime is one hour; a deployment can choose any whole number of seconds
 * between one minute and one day.
 */
const enrollmentProfileTtlSeconds = apiEnv.MATTRAX_ENROLLMENT_PROFILE_TTL_SECONDS;

/**
 * Device check-ins are the highest-volume MDM event. Repeated check-ins from
 * the same device fold into one audit row inside this window. `0` records
 * every request, which is only sensible for a small fleet or debugging.
 */
const auditCheckinCoalesceWindowMs =
  apiEnv.MDM_AUDIT_CHECKIN_COALESCE_SECONDS === undefined
    ? undefined
    : apiEnv.MDM_AUDIT_CHECKIN_COALESCE_SECONDS * 1_000;

/**
 * Fallback counters for this process.
 *
 * Module scope, so they outlive a request: the limiter layer is rebuilt per
 * request because Worker bindings are request-scoped, but the counts must not
 * be. One process serves the whole self-hosted deployment, so these are exact
 * there; in a Worker they are per isolate, which is why they are only a
 * fallback.
 */
const localRateLimitStore: RateLimitStore = new Map();

const WINDOWS_DIAGNOSTICS_UPLOAD_PATH = "/api/v1/windows-diagnostics/upload";

/**
 * Diagnostics uploads are large, unauthenticated until their scoped token is
 * checked, and intentionally absent from the general route classifier. Keep a
 * separate, low per-client ceiling so invalid tokens cannot fan out unbounded
 * body reads. This process-local backstop is exact for the self-hosted host;
 * Worker isolates retain the same bounded per-isolate behaviour as the other
 * local fallback counters.
 */
const windowsDiagnosticsUploadRateLimitRule = {
  bucket: "mdm",
  limit: 30,
  windowSeconds: 60,
} as const;

const windowsDiagnosticsUploadRateLimitStore: RateLimitStore = new Map();

const consumeWindowsDiagnosticsUploadRateLimit = localConsumer({
  store: windowsDiagnosticsUploadRateLimitStore,
});

const checkWindowsDiagnosticsUploadRateLimit = (request: Request) =>
  consumeWindowsDiagnosticsUploadRateLimit(
    windowsDiagnosticsUploadRateLimitRule,
    `windows-diagnostics-upload:${clientKey(request, {
      trustForwarded: TRUST_PROXY_HEADERS,
      trustEdgeVerified: TRUST_EDGE_ADDRESS,
    })}`,
  );

const isWindowsDiagnosticsUpload = (request: Request) =>
  (request.method === "PUT" || request.method === "POST") &&
  new URL(request.url).pathname === WINDOWS_DIAGNOSTICS_UPLOAD_PATH;

const windowsDiagnosticsContentLengthTooLarge = (request: Request) => {
  const contentLength = Number(request.headers.get("content-length") ?? "0");

  return Number.isFinite(contentLength) && contentLength > WINDOWS_DIAGNOSTICS_MAX_BYTES;
};

/**
 * Charge the request to whichever limiter this deployment has.
 *
 * Shared Rate Limiting namespaces mean Cloudflare's edge limiter; without them
 * (local development, the self-hosted container) the process-local counters
 * are the limiter. Building the layer per request costs single-digit
 * microseconds and avoids retaining binding handles across request contexts.
 */
const rateLimiterLayer = (env: Env) => {
  const bindings = rateLimitBindingsFromEnv(env);
  const shared = Object.values(bindings).some((binding) => binding !== undefined);

  return shared
    ? RateLimiterCloudflare({
        bindings,
        store: localRateLimitStore,
        trustForwarded: TRUST_PROXY_HEADERS,
        trustEdgeVerified: TRUST_EDGE_ADDRESS,
      })
    : RateLimiterLocal({
        store: localRateLimitStore,
        trustForwarded: TRUST_PROXY_HEADERS,
        trustEdgeVerified: TRUST_EDGE_ADDRESS,
      });
};

const appAuth = makeAppAuth(apiEnv.ORIGIN, {
  sso: makeSsoStrategy(),
  // Break-glass recovery completes through the same session machinery as SSO,
  // so the issued session is subject to the normal revision and policy checks.
  recovery: makeRecoveryStrategy(),
});

const apiRoot = servedApiRoot;

const authHttps = Http.make(appAuth, {
  origin: apiEnv.ORIGIN,
  cookie: { name: sessionCookie },
  trustedOrigins: apiEnv.TRUSTED_ORIGINS?.split(",")
    .map((origin) => origin.trim())
    .filter(Boolean),
});

/**
 * The upstream auth HTTP combinators do not preserve the requirement channel
 * through this composition. Name the one requirement the app must satisfy —
 * the auth services from `authLive` — without erasing the layer's output or
 * error channel.
 */
const authHandlerLayer = authHttps.handlers(apiRoot);

const authHandlers = authHandlerLayer as Layer.Layer<
  Layer.Success<typeof authHandlerLayer>,
  Layer.Error<typeof authHandlerLayer>,
  HttpRouter.HttpRouter | HttpRouter.Request<"Requires", AuthLiveServices>
>;

const authMiddleware = <A, E, R>(layer: Layer.Layer<A, E, R>) =>
  authHttps.middleware(layer) as Layer.Layer<
    A,
    E | Layer.Error<typeof authHandlerLayer>,
    R | HttpRouter.HttpRouter | HttpRouter.Request<"Requires", AuthLiveServices>
  >;

// Proof delivery is not part of authentication: passkeys never leave the
// browser and verification codes are delivered by EnterpriseAuth.

/**
 * The OpenAPI document is static for a build. Building it lazily once per
 * isolate keeps it out of the global scope and stops every API request from
 * paying for it (the previous Scalar layer generated it eagerly each request).
 */
let cachedOpenApi: ReturnType<typeof OpenApi.fromApi> | undefined;

const openApiResponse = () => {
  cachedOpenApi ??= OpenApi.fromApi(apiRoot);

  return HttpServerResponse.jsonUnsafe(cachedOpenApi);
};

/**
 * The management webhook contract is a separate document: these routes are
 * implemented by a customer's management backend, not by this API.
 */
const managementWebhookOpenApiResponse = () =>
  HttpServerResponse.jsonUnsafe(managementWebhookOpenApi());

const apiDocsResponse = () => HttpServerResponse.html(apiDocsHtml);

const applicationHandlers = Layer.mergeAll(
  HttpApiBuilder.group(apiRoot, "EnterpriseAccount", enterpriseAccountHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseApi", enterpriseHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseSchool", enterpriseSchoolHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseApplication", enterpriseApplicationHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseCutover", enterpriseCutoverHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseGroup", enterpriseGroupHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseAde", enterpriseAdeHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseAttribute", enterpriseAttributeHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseDashboard", enterpriseDashboardHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseVppUser", enterpriseVppUserHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseWatch", enterpriseWatchHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseDeviceView", enterpriseDeviceViewHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseDeviceHandover", enterpriseDeviceHandoverHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseIdentity", enterpriseIdentityHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseOnboarding", enterpriseOnboardingHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseUser", enterpriseUserHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseSoftwareUpdate", enterpriseSoftwareUpdateHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseOsPolicy", enterpriseOsPolicyHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseList", enterpriseListHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseSoftwareCatalogue", enterpriseSoftwareCatalogueHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseWindows", enterpriseWindowsHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseApproval", enterpriseApprovalHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseJob", enterpriseJobHandlers),
  HttpApiBuilder.group(apiRoot, "FleetMigration", fleetMigrationHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseSelfService", enterpriseSelfServiceHandlers),
  HttpApiBuilder.group(apiRoot, "EnterpriseSelfServiceEntry", enterpriseSelfServiceEntryHandlers),
  HttpApiBuilder.group(apiRoot, "ScriptApi", scriptHandlers),
  HttpApiBuilder.group(apiRoot, "ScriptAgentApi", scriptAgentHandlers),
  HttpApiBuilder.group(apiRoot, "RestrictedSoftwareApi", restrictedSoftwareHandlers),
  HttpApiBuilder.group(apiRoot, "PatchPolicyApi", patchPolicyHandlers),
  HttpApiBuilder.group(apiRoot, "RestrictedSoftwareAgentApi", restrictedSoftwareAgentHandlers),
  HttpApiBuilder.group(apiRoot, "SecurityApi", securityHandlers),
  HttpApiBuilder.group(apiRoot, "SecurityIngestApi", securityIngestHandlers),
  HttpApiBuilder.group(apiRoot, "SoftwareComplianceApi", softwareComplianceHandlers),
  HttpApiBuilder.group(apiRoot, "ApplicationUsageAgentApi", applicationUsageAgentHandlers),
  HttpApiBuilder.group(apiRoot, "AppleDM", appleMdmHandlers),
).pipe(authMiddleware);

const handlersLayer = Layer.mergeAll(
  applicationHandlers,
  authHandlers,
  // The services deployment owns Stripe and pushes entitlements here.
  billingEntitlementRoutes({ token: apiEnv.SERVICES_TOKEN }),
  HttpRouter.add("GET", "/api/health", HttpServerResponse.text("ok")),
  HttpRouter.add("GET", "/health", HttpServerResponse.text("ok")),
  HttpRouter.add(
    "GET",
    "/api/version",
    HttpServerResponse.json({ version } satisfies { version: string }),
  ),
  ...deploymentUpdateRoutes({
    disabled: hostedDeployment,
    service: deploymentUpdateService,
  }),
  HttpRouter.add("GET", "/api/openapi.json", Effect.sync(openApiResponse)),
  HttpRouter.add(
    "GET",
    "/api/webhooks/openapi.json",
    Effect.sync(managementWebhookOpenApiResponse),
  ),
  HttpRouter.add("GET", "/api/docs", Effect.sync(apiDocsResponse)),
  // The DiagnosticLog CSP uploads its ZIP to this scoped URL. It is a raw
  // route because the body is binary and the device presents a signed token,
  // not a tenant session.
  ...["PUT" as const, "POST" as const].map((method) =>
    HttpRouter.add(method, WINDOWS_DIAGNOSTICS_UPLOAD_PATH, (request) =>
      Effect.flatMap(EnterpriseServiceTag, (service) =>
        Effect.map(
          service.uploadWindowsDiagnostics(request),
          (result: { status: number; body: unknown }) =>
            HttpServerResponse.jsonUnsafe(result.body, { status: result.status }),
        ),
      ),
    ),
  ),
);

const apiLayer = Layer.mergeAll(
  HttpApiBuilder.layer(apiRoot).pipe(Layer.provide(handlersLayer)),
  appleMdmRoutes,
  appleByodRoutes,
  scepRoutes,
  scimRoutes,
);

const appLayer = apiLayer.pipe(Layer.provide(HttpServer.layerServices));

const databaseLayer = (env: Env) => {
  // The Node host extends the binding with TLS options parsed from
  // `DATABASE_URL`; the Workers binding never has them.
  // SAFETY: the extra field is optional and only the Node entry sets it.
  const hyperdrive = env.HYPERDRIVE as Env["HYPERDRIVE"] & {
    ssl?: false | { rejectUnauthorized: boolean };
  };
  const config = databaseConfigFromFields({
    host: hyperdrive.host,
    port: hyperdrive.port,
    user: hyperdrive.user,
    password: hyperdrive.password,
    database: hyperdrive.database,
    ssl: hyperdrive.ssl,
  });

  return MysqlClient.layer(mysqlClientOptions(config));
};

const storageBucketFor = (env: Env): Parameters<typeof R2.layer>[0] => ({
  head: (key) => env.STORAGE.head(key),
  get: (key) => env.STORAGE.get(key),
  put: (key, value, options) => env.STORAGE.put(key, value, options),
  delete: (keys) => env.STORAGE.delete(Schema.is(Schema.String)(keys) ? keys : [...keys]),
  list: (options) =>
    env.STORAGE.list(
      options
        ? {
            ...options,
            include: options.include ? [...options.include] : undefined,
          }
        : undefined,
    ),
});

/**
 * Deployment-wide Google Workspace directory credentials.
 *
 * Parsed once at boot. A malformed document is reported without echoing it:
 * the value is a private key. Tenants that save their own key do not depend on
 * this; it is only the self-hosted "configure once" fallback.
 */
const googleWorkspaceCredentials = (): GoogleWorkspaceCredentials | undefined => {
  if (!apiEnv.GOOGLE_WORKSPACE_SERVICE_ACCOUNT_JSON || !apiEnv.GOOGLE_WORKSPACE_ADMIN_EMAIL)
    return undefined;

  try {
    return Effect.runSync(
      decodeDeploymentCredentials({
        serviceAccountJson: apiEnv.GOOGLE_WORKSPACE_SERVICE_ACCOUNT_JSON,
        adminEmail: apiEnv.GOOGLE_WORKSPACE_ADMIN_EMAIL,
        customer: apiEnv.GOOGLE_WORKSPACE_CUSTOMER,
      }),
    );
  } catch {
    console.error(
      "Google Workspace directory sync is disabled: the deployment service-account configuration is invalid.",
    );

    return undefined;
  }
};

const googleCredentials = googleWorkspaceCredentials();

/** Resolve one tenant's Workspace credentials, preferring its sealed key. */
const resolveGoogleCredentials = (db: EnterpriseDb, env: Env) => (organizationId: string) =>
  loadGoogleDirectoryConfig({
    db,
    organizationId,
    authSecret: env.AUTH_SECRET,
    deployment: googleCredentials,
  }).pipe(
    Effect.map((loaded) => loaded?.credentials ?? null),
    Effect.catch((error) =>
      Effect.sync(() => {
        console.error(
          "Google Workspace credentials unavailable",
          organizationId,
          Predicate.isError(error) ? error.message : "unknown error",
        );

        return null;
      }),
    ),
  );

/** Scheduled Google Workspace sweep; tenants without credentials are skipped. */
const googleSyncEffect = (
  db: EnterpriseDb,
  env: Env,
  concurrency: number | undefined,
  onMembershipsChanged?: (
    organizationId: string,
    userIds: ReadonlyArray<string>,
  ) => Effect.Effect<void, unknown, HttpClient.HttpClient>,
) =>
  runScheduledGoogleSync({
    db,
    concurrency,
    resolveCredentials: resolveGoogleCredentials(db, env),
    onMembershipsChanged,
  });

/**
 * Run the scheduled Entra directory sweep. The Graph client is built only when
 * the deployment has Entra app credentials; otherwise the sweep returns
 * immediately so the rest of the cron job is unaffected.
 */
const entraSyncEffect = (
  db: EnterpriseDb,
  env: Env,
  concurrency: number | undefined,
  onMembershipsChanged?: (
    organizationId: string,
    userIds: ReadonlyArray<string>,
  ) => Effect.Effect<void, unknown, HttpClient.HttpClient>,
) => {
  if (!env.AZURE_CLIENT_ID || !env.AZURE_CLIENT_SECRET)
    return runScheduledEntraSync({ db, concurrency, onMembershipsChanged });

  return Effect.scoped(
    Effect.gen(function* () {
      const context = yield* Layer.build(
        AzureGraphLive({
          clientId: env.AZURE_CLIENT_ID,
          clientSecret: env.AZURE_CLIENT_SECRET,
          origin: env.ORIGIN,
        }),
      );

      return yield* runScheduledEntraSync({
        db,
        graph: Context.get(context, AzureGraph),
        concurrency,
        onMembershipsChanged,
      });
    }),
  );
};

/**
 * Build the provider call used by the Entra consent reconciliation pass. The
 * request path queues revocation; this is the durable retry when the isolate
 * froze, the process died or the queue dropped the job.
 */
const entraConsentRevoker = (env: Env) =>
  env.AZURE_CLIENT_ID && env.AZURE_CLIENT_SECRET
    ? (input: { readonly azureTenantId: string }) =>
        Effect.scoped(
          Effect.gen(function* () {
            const context = yield* Layer.build(
              AzureGraphLive({
                clientId: env.AZURE_CLIENT_ID!,
                clientSecret: env.AZURE_CLIENT_SECRET!,
                origin: env.ORIGIN,
              }),
            );
            const graph = Context.get(context, AzureGraph);

            return yield* Effect.suspend(() =>
              graph.revokeDelegatedConsent(input.azureTenantId),
            ).pipe(
              Effect.map((revocation) => ({
                status: "revoked" as const,
                grantsRemoved: revocation.grantsRemoved,
              })),
              Effect.catchCause((cause) => {
                const error = Cause.squash(cause);
                const reason = (error instanceof Error ? error.message : String(error)).slice(
                  0,
                  200,
                );
                const grantsRemoved = Schema.is(Schema.Struct({ grantsRemoved: Schema.Number }))(
                  error,
                )
                  ? error.grantsRemoved
                  : 0;

                return Effect.succeed({ status: "failed" as const, reason, grantsRemoved });
              }),
              Effect.timeoutOrElse({
                duration: "20 seconds",
                orElse: () =>
                  Effect.succeed({
                    status: "failed" as const,
                    reason: "Microsoft Graph did not respond in time.",
                    grantsRemoved: 0,
                  }),
              }),
            );
          }),
        )
    : undefined;

/**
 * Windows enrollment/management failure diagnostics are kept for the same
 * window by the delivery panel and the daily prune, so the count an operator
 * sees is what maintenance actually retains.
 */
const windowsFailureRetentionDays = 30;

const onboardingReplyTo = () => apiEnv.MATTRAX_ONBOARDING_REPLY_TO ?? DEFAULT_ONBOARDING_REPLY_TO;

const onboardingSupportEmail = () =>
  apiEnv.MATTRAX_ONBOARDING_SUPPORT_EMAIL ?? ONBOARDING_SUPPORT_EMAIL;

/**
 * Resolve once: the verification hook and the delayed welcome sweep must render
 * the same brand even when the first attempt was lost.
 */
const onboardingBranding = resolveDeploymentBranding(apiEnv);

const onboardingSince = apiEnv.MATTRAX_ONBOARDING_SINCE
  ? DateTime.toDateUtc(apiEnv.MATTRAX_ONBOARDING_SINCE)
  : null;

/**
 * The mailer settings live in two places: the Cloudflare binding on `Env` and
 * the parsed deployment variables on `apiEnv` (some are only declared when a
 * deploy supplies them). This keeps the selection call sites to one expression.
 */
const resolveMailer = (env: Env) =>
  selectMailer({
    ORIGIN: env.ORIGIN,
    // SAFETY: the Worker binding implements the structured `send` overload used by the adapter.
    EMAIL: env.EMAIL as SendEmail | undefined,
    MATTRAX_EMAIL_DISABLED: apiEnv.MATTRAX_EMAIL_DISABLED,
    MAIL_TRANSPORT: apiEnv.MAIL_TRANSPORT,
    MAIL_FROM: apiEnv.MAIL_FROM,
    MAIL_SMTP_HOST: apiEnv.MAIL_SMTP_HOST,
    MAIL_SMTP_PORT: apiEnv.MAIL_SMTP_PORT,
    MAIL_SMTP_SECURE: apiEnv.MAIL_SMTP_SECURE,
    MAIL_SMTP_USER: apiEnv.MAIL_SMTP_USER,
    MAIL_SMTP_PASSWORD: apiEnv.MAIL_SMTP_PASSWORD,
    MAIL_SMTP_HELO: apiEnv.MAIL_SMTP_HELO,
    DEV_MAILBOX: apiEnv.DEV_MAILBOX,
    DEV_MAILBOX_ALLOW_REMOTE: apiEnv.DEV_MAILBOX_ALLOW_REMOTE,
    DEV_MAILBOX_SECRET: apiEnv.DEV_MAILBOX_SECRET,
  });

const onboardingEmailsEnabled = () => {
  const value = apiEnv.MAINTENANCE_ONBOARDING_EMAILS?.trim().toLowerCase();

  return !(value === "0" || value === "false" || value === "off");
};

/**
 * Drain queued transactional mail outside the daily maintenance window. The
 * hourly trigger owns retries, so a provider outage costs minutes rather than a
 * day; `runMaintenance` also drains so a deployment with only the daily cron
 * still delivers.
 */
const emailOutboxJob = (env: Env) =>
  Effect.gen(function* () {
    const db = yield* Db;

    return yield* drainEmailOutbox({
      db,
      email: resolveMailer(env).transport,
      concurrency: apiEnv.MAINTENANCE_EMAIL_OUTBOX_CONCURRENCY,
      maxAttempts: apiEnv.MAINTENANCE_EMAIL_OUTBOX_MAX_ATTEMPTS,
    });
  });

/**
 * Deliver pending restricted-software violation events. Inventory writes mark
 * new violations with `notifiedAt = null`; this sweep signs the webhook and
 * queues the optional email, then records that the event went out.
 */
const restrictedSoftwareNotificationsJob = (
  env: Env,
  webhookDestination: WebhookDestinationPolicyService,
) =>
  Effect.gen(function* () {
    const db = yield* Db;

    return yield* notifyRestrictedSoftwareViolations({
      db,
      authSecret: env.AUTH_SECRET,
      email: resolveMailer(env).transport,
    });
  }).pipe(
    Effect.orDie,
    // The notification helper calls dispatchWebhookEvent directly, outside the
    // request graph; give it the same resolver as the API instead of the DoH
    // fallback.
    Effect.provideService(WebhookDestinationPolicy, webhookDestination),
    Effect.provide(Db.layer),
    Effect.provide(databaseLayer(env)),
  );

/**
 * Deliver new endpoint-security detections and unhealthy-agent alerts. The
 * API write path marks each row pending; this sweep signs the webhook, queues
 * the optional email, then records delivery.
 */
const securityNotificationsJob = (env: Env, webhookDestination: WebhookDestinationPolicyService) =>
  Effect.gen(function* () {
    const db = yield* Db;

    return yield* notifySecuritySignals({
      db,
      authSecret: env.AUTH_SECRET,
      email: resolveMailer(env).transport,
    });
  }).pipe(
    Effect.orDie,
    Effect.provideService(WebhookDestinationPolicy, webhookDestination),
    Effect.provide(Db.layer),
    Effect.provide(databaseLayer(env)),
  );

/**
 * Review the deployment origin's TLS certificate. Runs from the hourly trigger
 * so the code path is exercised often; the check itself is throttled to once an
 * hour, and the daily maintenance run reuses a fresh observation.
 */
const serverCertificateJob = () =>
  Effect.gen(function* () {
    const db = yield* Db;

    return yield* runServerCertificateCheck(db, { origin: apiEnv.ORIGIN });
  });

/**
 * Generate due dashboard reports. The daily run does this too, but a report
 * scheduled for a specific UTC hour would otherwise wait for 03:17; the hourly
 * trigger lets the hour setting mean what it says. Claiming a run per
 * `(report, period)` makes a second tick in the same hour a no-op.
 */
const dashboardReportsJob = (env: Env) =>
  Effect.gen(function* () {
    const db = yield* Db;
    const mailer = resolveMailer(env);

    if (!mailer.transport) return { due: 0, queued: 0, skipped: 0, failed: 0 };

    return yield* runScheduledReports({
      db,
      email: mailer.transport,
      from: mailer.sender,
    });
  });

/** Hosted endpoints derived from the single services origin. */
const services = servicesUrls(apiEnv.MATTRAX_SERVICES_URL);

/**
 * The Cloudflare Worker's push transport. Hosted Cloud signs relay requests
 * with the shared services token; a self-hosted deployment already holds a
 * licence key. A Node host overrides this with direct HTTP/2 delivery.
 */
const makeHostedApns = () =>
  hostedRelayApns({
    relayUrl: services.apnsRelay,
    servicesToken: apiEnv.SERVICES_TOKEN,
    licenseKey: apiEnv.MATTRAX_LICENSE_KEY,
  });

/**
 * Wake the devices affected by a directory membership change.
 *
 * Shared by the hourly sweep and the daily job: both write directory
 * memberships and must re-derive linked device groups before pushing, or a
 * change written during that tick is never seen by a later run (there are no
 * changed users to report).
 */
const makeMembershipRefresher = (db: EnterpriseDb, env: Env, apns: ApnsService.Service) => {
  const androidConfig = androidDeliveryConfig(apiEnv);

  // A cron tick owns a scoped DB pool that closes when the job returns, so
  // pushes here stay inline. The process-lifetime queue is request-only.
  const applePush = makeApplePush({
    db,
    schema,
    apns,
    authSecret: env.AUTH_SECRET,
  });

  return (organizationId: string, userIds: ReadonlyArray<string>) =>
    Effect.gen(function* () {
      // Device groups linked to directory groups must be recomputed before the
      // linked devices are woken, or a newly derived group policy would not be
      // part of their next check-in.
      yield* syncDirectoryGroupsForTenant(db, organizationId);

      const deviceIds = yield* linkedDeviceIdsForUsers(db, organizationId, userIds);

      if (deviceIds.length === 0) return;

      yield* runScheduledApplePush(applePush, deviceIds).pipe(
        logBestEffortFailure("apple_push", organizationId),
      );
      yield* syncAndroidPoliciesForTenant({
        db,
        config: androidConfig,
        organizationId,
        deviceIds,
      }).pipe(
        logBestEffortFailure("android_policy_sync", organizationId),
        Effect.provide(androidManagementLayer(androidConfig, hostedAndroidManagementOptions)),
      );
    });
};

/** Standalone scheduled Entra compliance sweep used by the hourly trigger. */
const entraComplianceJob = (env: Env) =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = new Date();

    if (!env.AZURE_CLIENT_ID || !env.AZURE_CLIENT_SECRET)
      return yield* runScheduledEntraCompliance({
        db,
        authSecret: apiEnv.AUTH_SECRET,
        now,
      });

    return yield* Effect.scoped(
      Effect.gen(function* () {
        const context = yield* Layer.build(
          AzureGraphLive({
            clientId: env.AZURE_CLIENT_ID!,
            clientSecret: env.AZURE_CLIENT_SECRET!,
            origin: env.ORIGIN,
          }),
        );

        return yield* runScheduledEntraCompliance({
          db,
          graph: Context.get(context, AzureGraph),
          authSecret: apiEnv.AUTH_SECRET,
          now,
        });
      }),
    );
  });

/** Standalone scheduled Entra sweep used by the hourly trigger. */
const entraSyncJob = (env: Env, apns: ApnsService.Service) =>
  Effect.gen(function* () {
    const db = yield* Db;

    // Directory membership changes can add or remove user-assigned policies.
    // Wake the linked devices so they converge without waiting for a poll.
    const refreshMemberships = makeMembershipRefresher(db, env, apns);

    return yield* entraSyncEffect(
      db,
      env,
      apiEnv.MAINTENANCE_ENTRA_SYNC_CONCURRENCY,
      refreshMemberships,
    );
  });

/** Standalone scheduled Google Workspace sweep used by the hourly trigger. */
const googleSyncJob = (env: Env, apns: ApnsService.Service) =>
  Effect.gen(function* () {
    const db = yield* Db;
    const refreshMemberships = makeMembershipRefresher(db, env, apns);

    return yield* googleSyncEffect(
      db,
      env,
      apiEnv.MAINTENANCE_GOOGLE_SYNC_CONCURRENCY,
      refreshMemberships,
    );
  });

type CryptoLayer = AuthLiveOptions["cryptoLayer"];

/**
 * Self-hosted billing is remote: the deployment pays the vendor for the whole
 * licence and never holds Stripe credentials. These variables are read from the
 * Node process directly because they are not part of the hosted Worker's
 * binding set.
 */
const remoteBillingConfig = () => {
  const licenseKey = apiEnv.MATTRAX_LICENSE_KEY;

  return licenseKey ? { url: services.billing, licenseKey } : undefined;
};

/** Report deployment usage to the cloud licence so seats stay in sync. */
const reportLicenseUsage = (db: EnterpriseDb, env: Env, identity?: DeploymentIdentityRuntime) =>
  Effect.gen(function* () {
    const config = remoteBillingConfig();

    if (!config) return;

    const usage = yield* deploymentUsage(db);

    yield* makeRemoteBillingService({
      ...config,
      origin: env.ORIGIN,
      ...(identity ? { identity } : {}),
    }).reportUsage(usage);
  });

/**
 * Send one signed heartbeat. This is intentionally lighter than the usage
 * report: it updates the licence's last-seen time and records which registered
 * key the deployment is currently using.
 */
const reportDeploymentHeartbeat = (env: Env, identity?: DeploymentIdentityRuntime) =>
  Effect.gen(function* () {
    const config = remoteBillingConfig();

    if (!config) return;

    const client = makeDeploymentIdentityClient({
      url: config.url,
      licenseKey: config.licenseKey,
    });

    yield* client.heartbeat({
      origin: env.ORIGIN,
      version,
      ...(identity
        ? {
            identity: {
              publicKey: identity.publicKey,
              fingerprint: identity.fingerprint,
              algorithm: identity.algorithm,
            },
            signer: identity,
          }
        : {}),
    });
  });

/** Resolve the identity for a scheduled job without failing the whole run. */
const scheduledDeploymentIdentity = (db: EnterpriseDb, env: Env) =>
  hostedDeployment
    ? Effect.succeed<DeploymentIdentityRuntime | undefined>(undefined)
    : ensureDeploymentIdentity(db, { authSecret: env.AUTH_SECRET }).pipe(
        Effect.catchCause((cause) =>
          Effect.sync(() => {
            console.warn(
              "Deployment identity is unavailable; scheduled reports will use the legacy identity.",
              cause,
            );

            return undefined;
          }),
        ),
      );

const decodeSubjectHeader = (value: string): string => {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
};

const makeAppLayer = (
  env: Env,
  cryptoLayer: CryptoLayer,
  httpClientLayer: Layer.Layer<HttpClient.HttpClient>,
  /**
   * A host-owned queue. Only supplied when this host caches the whole service
   * graph; a Worker passes nothing so the graph owns a request-scoped queue.
   */
  backgroundDelivery: BackgroundDeliveryService | undefined,
  /**
   * Host-selected push transport. The Worker omits it and keeps the relay; the
   * Node process supplies direct per-tenant HTTP/2 delivery.
   */
  apns: ApnsService.Service,
  /** Resolved-address policy shared by API, MDM and maintenance webhooks. */
  webhookDestination: WebhookDestinationPolicyService,
  /** Self-hosted Ed25519 identity; absent on hosted Cloud. */
  deploymentIdentity?: DeploymentIdentityRuntime,
) => {
  const androidConfig = androidDeliveryConfig(apiEnv);

  const staticEnvLayer = CoreEnv.layer({
    origin: env.ORIGIN,
    cloudAppleVendorCert: env.CLOUD_APPLE_VENDOR_CERT,
    cloudAppleVendorKey: env.CLOUD_APPLE_VENDOR_KEY,
    authSecret: env.AUTH_SECRET,
    appleProfileSigningCert: env.APPLE_PROFILE_SIGNING_CERT,
    appleProfileSigningKey: env.APPLE_PROFILE_SIGNING_KEY,
    appleProfileSigningChain: env.APPLE_PROFILE_SIGNING_CHAIN,
  });

  const appleMdmConfigLayer = AppleMdmConfig.layer({
    origin: env.ORIGIN,
    cloudAppleVendorCert: env.CLOUD_APPLE_VENDOR_CERT,
    cloudAppleVendorKey: env.CLOUD_APPLE_VENDOR_KEY,
    authSecret: env.AUTH_SECRET,
  });

  // The host selects the transport: the Worker keeps the HMAC-signed relay
  // because it cannot attach a per-tenant client certificate to `fetch`, while
  // the Node process sends HTTP/2 directly with each tenant's certificate.
  const apnsLayer = Layer.succeed(ApnsService, apns);

  // The routes exist whenever the feature is switched on; each request is
  // checked against its own URL, so a loopback ORIGIN does not expose the
  // mailbox when the deployment is reachable from a public host.
  const devMailbox = env.DEV_MAILBOX === "true";

  // Effect's request URL is usually a path; the mailbox check needs the
  // request host, so resolve it against the deployment origin.
  const mailboxAllowed = (request: { readonly url: string }) =>
    isDevMailboxEnabled(env, env.ORIGIN, new URL(request.url, env.ORIGIN).toString());

  const devMailboxSecret = env.DEV_MAILBOX_SECRET;

  // One selection serves the request path and cron: the Cloudflare binding,
  // an HTTP provider, the self-hosted SMTP relay, the local mailbox or an
  // explicit "disabled" state. A misconfiguration stays `undefined` here and
  // fails readiness instead of silently logging messages.
  const mailer = resolveMailer(env);
  const email = mailer.transport;

  const authLive = makeAuthLive({
    appAuth,
    cryptoLayer,
    authSecret: env.AUTH_SECRET,
    origin: env.ORIGIN,
    // Only same-site origins can share the deployment's WebAuthn relying party;
    // `passkeyProfile` drops anything that would widen the RP id.
    trustedOrigins: (apiEnv.TRUSTED_ORIGINS ?? "")
      .split(",")
      .map((value) => value.trim())
      .filter(Boolean),
  }).pipe(Layer.provide(Db.layer));

  const enterpriseAuthLive = makeEnterpriseAuthLive({
    appAuth,
    origin: env.ORIGIN,
    authSecret: env.AUTH_SECRET,
    // Use the same development mailbox as sign-in proofs so verification
    // codes are visible at /api/debug/emails locally.
    email,
    emailFrom: mailer.sender,
    onboardingReplyTo: onboardingReplyTo(),
    onboardingSupportEmail: onboardingSupportEmail(),
    onboardingBranding,
    trustedOrigins: (apiEnv.TRUSTED_ORIGINS ?? "")
      .split(",")
      .map((value) => value.trim())
      .filter(Boolean),
  }).pipe(
    // The auth service is built before the API service that depends on it, so
    // give it the same state Layers explicitly rather than relying on the
    // later merged request context.
    Layer.provideMerge(EnterpriseErrorDiagnostics.layer),
    Layer.provideMerge(OnboardingEmailWarnings.layer),
  );

  const storageBucket: Parameters<typeof R2.layer>[0] = storageBucketFor(env);

  const appleTrustLayer = Layer.effect(
    AppleMdmTrust,
    Effect.gen(function* () {
      const db = yield* Db;

      return AppleMdmTrust.of({
        requireSignature: true,
        // Each tenant has its own SCEP CA. The check-in identity certificate
        // names the tenant in its OU, so only that tenant's CAs are valid trust
        // anchors for the message signature. Retired CAs stay in the list until
        // their overlap window closes, so a rotation never rejects an identity
        // issued before it.
        caCertPems: (identityCertificateSubject) =>
          Effect.gen(function* () {
            if (!identityCertificateSubject) return [];

            // The forwarder may already have decoded the header.
            const subject = decodeSubjectHeader(identityCertificateSubject);

            const organizationId = parseSubjectDn(subject).find(
              (attribute) => attribute.type === "OU",
            )?.value;

            if (!organizationId) return [];

            return yield* loadTrustedScepCaCertificates(db, organizationId);
          }).pipe(
            Effect.mapError(
              (cause) => new MdmError({ message: `Could not load SCEP CA: ${String(cause)}` }),
            ),
          ),
      });
    }),
  ).pipe(Layer.provide(Db.layer));

  // Federated WSTEP is opt-in: discovery only advertises it when an audience
  // is configured, and policy/enroll then require a verifiable Entra JWT.
  const windowsFederatedAudience = apiEnv.WINDOWS_FEDERATED_AUDIENCE ?? env.AZURE_CLIENT_ID;

  const windowsFederated = windowsFederatedAudience
    ? { enabled: true, audience: windowsFederatedAudience, clientId: env.AZURE_CLIENT_ID }
    : undefined;

  const managementBackendLayer = ManagementBackendEnterpriseLive.layer(env.ORIGIN, {
    apns,
    authSecret: env.AUTH_SECRET,
    webhookDestination,
    // Only a cached host graph injects a queue. Workers rebuild per request,
    // and queue workers inherit this graph's request-bound I/O, so a queue
    // cannot be shared across invocations ("AsyncLocalStorage bound function").
    backgroundDelivery,
    // Tenant-scoped enrollment URLs carry a signed tenant token, so Cloud no
    // longer needs a deployment-wide pin. An explicitly configured pin is kept
    // as a fallback for single-tenant deployments that still use the old
    // un-scoped discovery URL.
    windowsOrganizationId: apiEnv.WINDOWS_ORGANIZATION_ID,
    requireWindowsDeviceIdentity: true,
    requireAppleDeviceIdentity: true,
    planLimits,
    windowsFederated,
    // Uploaded `.pkg` artefacts are served to devices through a signed,
    // expiring URL on the MDM origin; the protocol layer never exposes R2 keys.
    readApplicationObject: async (key) => {
      const object = await env.STORAGE.get(key);

      if (!object) return null;

      return new Uint8Array(await object.arrayBuffer());
    },
    // The MDM check-in owns the moment an uninstall is confirmed by inventory;
    // returning the Apps and Books seat here keeps the licence pool correct
    // without a separate scheduled reconciliation.
    releaseAppleVppLicence: async ({ db, organizationId, deviceId, adamId }) =>
      Effect.runPromise(
        appleBusinessManager
          .releaseVppLicence({
            store: makeVppStore(db),
            organizationId,
            deviceId,
            adamId,
            authSecret: env.AUTH_SECRET,
          })
          .pipe(
            Effect.match({
              onSuccess: () => true,
              onFailure: () => false,
            }),
          ),
      ),
    // Use the same signing identity and challenge lifetime as the enrollment
    // profile download when an ADE device asks for its profile inline.
    appleProfileSigning:
      env.APPLE_PROFILE_SIGNING_CERT ||
      env.APPLE_PROFILE_SIGNING_KEY ||
      env.APPLE_PROFILE_SIGNING_CHAIN
        ? {
            certificatePem: env.APPLE_PROFILE_SIGNING_CERT,
            privateKeyPem: env.APPLE_PROFILE_SIGNING_KEY,
            chainPem: env.APPLE_PROFILE_SIGNING_CHAIN,
          }
        : undefined,
    enrollmentProfileTtlSeconds,
    auditCheckinCoalesceWindowMs,
  }).pipe(Layer.provide(Db.layer));

  const azureGraphLayer =
    env.AZURE_CLIENT_ID && env.AZURE_CLIENT_SECRET
      ? AzureGraphLive(
          {
            clientId: env.AZURE_CLIENT_ID,
            clientSecret: env.AZURE_CLIENT_SECRET,
            origin: env.ORIGIN,
          },
          hostedAzureGraphOptions,
        )
      : Layer.empty;

  // Hosted Cloud forwards tenant billing to the services deployment. A
  // self-hosted deployment uses the licence API on the same service; neither
  // path needs a Stripe secret in the application.
  const servicesBilling = apiEnv.SERVICES_TOKEN
    ? makeServicesBillingService({
        url: services.origin,
        token: apiEnv.SERVICES_TOKEN,
        origin: env.ORIGIN,
      })
    : undefined;
  const remoteBilling = servicesBilling ? undefined : remoteBillingConfig();
  const billing =
    servicesBilling ??
    (remoteBilling
      ? makeRemoteBillingService({
          ...remoteBilling,
          origin: env.ORIGIN,
          ...(deploymentIdentity ? { identity: deploymentIdentity } : {}),
        })
      : undefined);

  // Self-hosted deployments ask the services deployment to vendor-sign a
  // public CSR. Hosted Cloud keeps its own vendor flow, so it never enables
  // this client even if a shared services token is present.
  const apnsIdentity =
    !hostedDeployment && apiEnv.MATTRAX_LICENSE_KEY
      ? makeApnsIdentityClient({
          url: services.origin,
          licenseKey: apiEnv.MATTRAX_LICENSE_KEY,
        })
      : undefined;

  const enterpriseServiceLayer = EnterpriseService({
    // The Docker image also carries CF_VERSION_METADATA, so the explicit
    // MATTRAX_CLOUD switch is the only safe hosted/self-hosted signal here.
    deployment: { hosted: hostedDeployment },
    apns,
    billing: { planLimits },
    apple: {
      android: androidConfig,
      backgroundDelivery,
      enrollmentProfileTtlSeconds,
      apnsIdentity,
    },
    windows: {
      federated: windowsFederatedAudience ? { audience: windowsFederatedAudience } : undefined,
      // Match the delivery panel's "in N days" window to what maintenance keeps.
      failureRetentionDays: windowsFailureRetentionDays,
    },
    softwareUpdates: {
      // The SOFA feed is public and refreshable at most a few times a day.
      // Failure cooldowns keep an outage from adding a timeout to every
      // dashboard request; disabling it leaves macOS statuses unknown.
      feedUrl: apiEnv.SOFA_FEED_URL,
      cacheTtlMs: (apiEnv.SOFA_FEED_CACHE_SECONDS ?? 6 * 60 * 60) * 1_000,
      retryMs: (apiEnv.SOFA_FEED_RETRY_SECONDS ?? 15 * 60) * 1_000,
      timeoutMs: apiEnv.SOFA_FEED_TIMEOUT_MS ?? 5_000,
      supportedMajors: apiEnv.SOFA_FEED_SUPPORTED_MAJORS ?? 3,
      disabled: /^(1|true|yes|on)$/i.test(apiEnv.SOFA_FEED_DISABLED ?? ""),
    },
    email: {
      transport: email,
      // `MAIL_FROM` decides the envelope sender for every provider; the
      // invitation-specific override still wins when an operator wants the
      // branded address only for invites.
      invitationFromEmail: apiEnv.MATTRAX_INVITATION_FROM ?? mailer.sender.email,
      branding: onboardingBranding,
    },
    directory: {
      azureClientId: env.AZURE_CLIENT_ID,
      googleWorkspace: googleCredentials,
    },
    operations: {
      webhookDestination,
    },
  }).pipe(
    Layer.provide(billing ? BillingServiceLive(billing) : Layer.empty),
    Layer.provideMerge(applicationStoreServiceLayer()),
    Layer.provideMerge(EnterpriseErrorDiagnostics.layer),
    // This Layer is an isolate-wide, I/O-free singleton even though the
    // surrounding request service graph is rebuilt for each Worker request.
    Layer.provideMerge(SoftwareUpdateCache.layer),
    // Merge auth into the service layer's output so raw routes (the SSE
    // stream) can resolve it from the request context too.
    Layer.provideMerge(enterpriseAuthLive),
    Layer.provide(staticEnvLayer),
    Layer.provide(R2.layer(storageBucket)),
    Layer.provide(apnsLayer),
    Layer.provide(Db.layer),
    Layer.provide(azureGraphLayer),
  );

  const appleMdmServicesLayer = AppleMdmServicesLive.pipe(
    Layer.provide(AppleMdmTopic.layer),
    Layer.provide(managementBackendLayer),
    Layer.provide(appleMdmConfigLayer),
    Layer.provide(appleTrustLayer),
  );

  const windowsMdmServicesLayer = WindowsMdmServiceLive({ origin: env.ORIGIN }).pipe(
    Layer.provide(WindowsCheckinPortFromManagementBackend),
    Layer.provide(managementBackendLayer),
  );

  const scepRepositoryLayer = ScepRepositoryLive.portsWithOptions({
    authSecret: env.AUTH_SECRET,
  }).pipe(Layer.provide(Db.layer));

  const servicesLayer = Layer.mergeAll(
    OnboardingEmailWarnings.layer,
    enterpriseServiceLayer,
    // The check-in route verifies Apple Watch pairing tokens itself, so the
    // request context needs the same config the MDM service layer consumes.
    appleMdmConfigLayer,
    appleMdmServicesLayer,
    windowsMdmServicesLayer,
    ScepService,
    scepRepositoryLayer,
    AzureOidcLive(),
    androidManagementLayer(androidConfig, hostedAndroidManagementOptions),
  );

  const appWithDevRoutes = Layer.mergeAll(
    // Registered first so every route added below is wrapped by it.
    loginAttemptObserver,
    appLayer,
    windowsMdmRoutes,
    ssoRoutes({
      origin: env.ORIGIN,
      clientId: env.AZURE_CLIENT_ID,
      clientSecret: env.AZURE_CLIENT_SECRET,
      authSecret: env.AUTH_SECRET,
    }).pipe(Layer.provide(HttpServer.layerServices)),
    mcpOAuthRoutes({ origin: env.ORIGIN }).pipe(Layer.provide(HttpServer.layerServices)),
    ...(devMailbox
      ? [
          HttpRouter.add("GET", "/api/debug/emails", (debugRequest) => {
            // A shared secret is optional locally and mandatory whenever the
            // remote opt-in is used, so an exposed dev deployment cannot leak
            // verification links to arbitrary callers.
            const supplied = debugRequest.headers["x-dev-mailbox-secret"];

            if (
              !mailboxAllowed(debugRequest) ||
              (devMailboxSecret && !timingSafeStringEqual(supplied ?? "", devMailboxSecret))
            )
              return Effect.succeed(HttpServerResponse.text("Not Found", { status: 404 }));

            return HttpServerResponse.json(listDevEmails());
          }).pipe(Layer.provide(HttpServer.layerServices)),
          // Runs the same bounded sweeps the daily cron uses, in this isolate,
          // so browser tests can prove once-only welcome mail without waiting
          // for a scheduler. The `/api/debug/` prefix is excluded from analytics
          // and access is gated exactly like the mailbox.
          HttpRouter.add("POST", "/api/debug/onboarding-emails", (debugRequest) =>
            Effect.gen(function* () {
              const supplied = debugRequest.headers["x-dev-mailbox-secret"];

              if (
                !mailboxAllowed(debugRequest) ||
                (devMailboxSecret && !timingSafeStringEqual(supplied ?? "", devMailboxSecret))
              )
                return HttpServerResponse.text("Not Found", { status: 404 });

              const db = yield* Db;

              const welcome = yield* runWelcomeEmailSweep({
                db,
                email,
                origin: env.ORIGIN,
                replyTo: onboardingReplyTo(),
                supportEmail: onboardingSupportEmail(),
                branding: onboardingBranding,
              });

              const followUp = onboardingEmailsEnabled()
                ? yield* runOnboardingEmails({
                    db,
                    email,
                    origin: env.ORIGIN,
                    replyTo: onboardingReplyTo(),
                    supportEmail: onboardingSupportEmail(),
                    followUpDays: apiEnv.MAINTENANCE_ONBOARDING_FOLLOW_UP_DAYS ?? 7,
                    windowDays: apiEnv.MAINTENANCE_ONBOARDING_WINDOW_DAYS ?? 7,
                    cooldownDays: apiEnv.MAINTENANCE_ONBOARDING_COOLDOWN_DAYS ?? 7,
                    since: onboardingSince,
                  })
                : null;

              return yield* HttpServerResponse.json({ welcome, followUp });
            }),
          ).pipe(Layer.provide(HttpServer.layerServices)),
        ]
      : []),
    androidRoutes({
      origin: env.ORIGIN,
      authSecret: env.AUTH_SECRET,
      config: androidConfig,
      planLimits,
      ...hostedAndroidRouteOptions,
    }).pipe(Layer.provide(HttpServer.layerServices)),
    // Authenticated, tenant-scoped SSE invalidation. Mounted as a raw route so
    // it can return a bounded streaming body instead of an HttpApi JSON value.
    realtimeRoutes({ authSecret: env.AUTH_SECRET }).pipe(Layer.provide(HttpServer.layerServices)),
  );

  const scimNotifierLayer = Layer.succeed(
    ScimMembershipNotifier,
    (
      db: EnterpriseDb,
      organizationId: string,
      userIds: ReadonlyArray<string>,
      linkedDeviceIds: ReadonlyArray<string> = [],
    ) =>
      Effect.gen(function* () {
        const deviceIds = [
          ...new Set([
            ...(yield* linkedDeviceIdsForUsers(db, organizationId, userIds)),
            ...linkedDeviceIds,
          ]),
        ];

        if (deviceIds.length === 0) return;

        const applePush = makeApplePush({
          db,
          schema,
          apns,
          authSecret: env.AUTH_SECRET,
          backgroundDelivery,
        });

        yield* applePush
          .pushAppleDevices(deviceIds, { organizationId })
          .pipe(logBestEffortFailure("apple_push", organizationId));
        yield* syncAndroidPoliciesForTenant({
          db,
          config: androidConfig,
          organizationId,
          deviceIds,
        }).pipe(
          logBestEffortFailure("android_policy_sync", organizationId),
          Effect.provide(androidManagementLayer(androidConfig, hostedAndroidManagementOptions)),
        );
      }),
  );

  // One tracer for the whole request graph. Effect creates a span for
  // `Effect.withSpan` and for every SQL statement, so service code and MySQL
  // are instrumented without threading anything through. The web handler uses
  // the same instance to open the request's root span. `provideMerge` keeps
  // the service in the layer's output, which is the context the request fiber
  // runs in; a plain `provide` would only cover layer construction.
  const telemetryLayer = Layer.succeed(Tracer.Tracer, telemetry.tracer);

  return appWithDevRoutes.pipe(
    Layer.provide(scimNotifierLayer),
    // `provideMerge` keeps the MDM/SCEP service instances in the layer's
    // output. With plain `provide` the routes were built, but their handlers
    // failed at request time with `Service not found: ScepService`.
    Layer.provideMerge(servicesLayer),
    // Merge auth into the output too: the raw realtime route resolves it from
    // the request context, and plain `provide` only satisfies construction.
    Layer.provideMerge(authLive),
    Layer.provideMerge(Db.layer),
    Layer.provide(databaseLayer(env)),
    // Keep the client in the request fiber context, not only in layer
    // construction: raw HttpRouter routes (MDM, SCEP, SCIM) resolve it when an
    // audit/webhook dispatch runs.
    Layer.provideMerge(httpClientLayer),
    // Raw MDM/audit paths (Windows check-ins in particular) dispatch webhooks
    // outside the API service graph, so the resolver must be in the request
    // fibre's context rather than only in layer construction.
    Layer.provideMerge(Layer.succeed(WebhookDestinationPolicy, webhookDestination)),
    Layer.provideMerge(telemetryLayer),
  );
};

/**
 * Services the fetch entrypoint supplies to the router. The list is explicit:
 * `makeRequestContext` adds each key with `Context.add`, so a renamed or
 * removed service fails to compile instead of disappearing into an untyped
 * string-keyed map.
 */
export type AppRequestServices =
  | EnterpriseAnalyticsService
  | SoftwareUpdateBackground
  | BackgroundDeliveryKeepAlive
  | LoginAttemptBackground;

type RequestServiceValues = {
  readonly analytics: EnterpriseAnalyticsService["Service"];
  readonly softwareUpdate: SoftwareUpdateBackground["Service"];
  readonly backgroundDelivery: BackgroundDeliveryKeepAlive["Service"];
  readonly loginAttempts: LoginAttemptBackground["Service"];
  readonly parentSpan: Option.Option<Tracer.AnySpan>;
};

const makeRequestContext = (services: RequestServiceValues): Context.Context<AppRequestServices> =>
  Context.empty().pipe(
    Context.add(EnterpriseAnalyticsService, services.analytics),
    Context.add(SoftwareUpdateBackground, services.softwareUpdate),
    Context.add(BackgroundDeliveryKeepAlive, services.backgroundDelivery),
    Context.add(LoginAttemptBackground, services.loginAttempts),
    Context.addOrOmit(Tracer.ParentSpan, services.parentSpan),
  );

type AppLayer = ReturnType<typeof makeAppLayer>;

type RouterRequestServices = Exclude<
  | HttpRouter.Request.Only<"Requires", Layer.Services<AppLayer>>
  | HttpRouter.Request.Only<"GlobalRequires", Layer.Services<AppLayer>>,
  Layer.Success<AppLayer> | Scope.Scope | HttpServerRequest.HttpServerRequest
>;

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

type Expect<T extends true> = T;

/**
 * Compile-time guard: the request context must contain exactly the services
 * this entrypoint knows how to build. Adding a service to the context without
 * updating the declaration fails here.
 */
export type RequestServicesAreExplicit = Expect<
  Equal<
    AppRequestServices,
    | EnterpriseAnalyticsService
    | SoftwareUpdateBackground
    | BackgroundDeliveryKeepAlive
    | LoginAttemptBackground
  >
>;

/**
 * Compile-time guard: no route may leave an unnamed request requirement after
 * the app layer provides its services. A future `any` or `unknown` in this
 * position would break the typed `Context` passed to `toWebHandler`.
 */
export type RouterRequestServicesAreEmpty = Expect<Equal<RouterRequestServices, never>>;

/**
 * Build a Web handler for an environment. `toWebHandler` owns the layer's scope
 * and serves every request through it; the Cloudflare entry rebuilds per
 * request (one isolate, short-lived), while the Node entry caches it so the
 * MySQL pool and password admission survive across requests.
 */
const getAppHandler = (
  env: Env,
  cryptoLayer: CryptoLayer,
  httpClientLayer: Layer.Layer<HttpClient.HttpClient>,
  backgroundDelivery: BackgroundDeliveryService | undefined,
  apns: ApnsService.Service,
  webhookDestination: WebhookDestinationPolicyService,
  deploymentIdentity?: DeploymentIdentityRuntime,
) => {
  return HttpRouter.toWebHandler(
    makeAppLayer(
      env,
      cryptoLayer,
      httpClientLayer,
      backgroundDelivery,
      apns,
      webhookDestination,
      deploymentIdentity,
    ),
  );
};

const deploymentId = (env: Env): string | null => env.CF_VERSION_METADATA?.id ?? null;

let reportedMissingPostHogKey = false;
let reportedUnsealedDeploymentIdentity = false;

const reportMissingPostHogKey = (): void => {
  if (reportedMissingPostHogKey) return;

  reportedMissingPostHogKey = true;
  console.warn(
    "[posthog] POSTHOG_KEY is not configured on the mattrax-api Worker; product analytics and error tracking are disabled.",
  );
};

/**
 * Prove object storage is writable, readable and deletable with one real probe
 * object. A read-only volume or an unbound bucket fails here instead of on the
 * first upload, backup or download.
 */
const checkStorageReady = (env: Env): Effect.Effect<"ok", unknown> =>
  Effect.gen(function* () {
    const key = `__readiness/${crypto.randomUUID()}`;
    let deleteFailure: Cause.Cause<Cause.UnknownError> | undefined;

    const probe = Effect.gen(function* () {
      const object = yield* Effect.tryPromise(() =>
        env.STORAGE.put(key, "ok", {
          httpMetadata: {
            contentType: "text/plain; charset=utf-8",
            cacheControl: "no-store",
          },
        }),
      );

      if (!object) return yield* Effect.fail(new Error("storage probe put returned no object"));

      const head = yield* Effect.tryPromise(() => env.STORAGE.head(key));

      if (!head) return yield* Effect.fail(new Error("storage probe object is not readable"));
    }).pipe(
      // The delete is a finalizer, so it also runs when the readiness deadline
      // interrupts a hung probe; finalizers are uninterruptible, so the probe
      // object is not orphaned in the bucket.
      Effect.onExit(() =>
        Effect.exit(Effect.tryPromise(() => env.STORAGE.delete(key))).pipe(
          Effect.tap((exit) =>
            Effect.sync(() => {
              if (Exit.isFailure(exit)) deleteFailure = exit.cause;
            }),
          ),
          Effect.asVoid,
        ),
      ),
    );

    const probeExit = yield* Effect.exit(probe);

    if (Exit.isFailure(probeExit)) return yield* Effect.failCause(probeExit.cause);
    if (deleteFailure !== undefined) return yield* Effect.failCause(deleteFailure);

    return "ok" as const;
  });

/**
 * Outbound email is either configured, captured by the local dev mailbox, or
 * explicitly declared disabled. Silence is not accepted: a deployment that
 * forgot the transport must not report ready while every sign-in email fails.
 * The reason is deliberately generic, and secrets never reach the probe.
 */
const checkMailerReady = (env: Env): "ok" | "skipped" => mailerReadiness(resolveMailer(env));

const readinessResponse = async (
  env: Env,
  requestId: string,
  database: ReturnType<typeof databaseLayer>,
  probes: ReadinessProbes,
  deploymentIdentity?: DeploymentIdentityRuntime,
): Promise<Response> => {
  const result = await Effect.runPromise(
    checkReadiness({
      checkDatabase: () => probes.database.get(checkDatabaseReady(database)),
      checkStorage: () => probes.storage.get(checkStorageReady(env)),
      checkMailer: () => probes.mailer.get(Effect.sync(() => checkMailerReady(env))),
      version,
      deploymentId: deploymentIdentity?.deploymentId ?? deploymentId(env),
    }),
  );

  return withRequestId(
    new Response(JSON.stringify(result.body), {
      status: result.httpStatus,
      headers: {
        "content-type": "application/json; charset=utf-8",
        "cache-control": "no-store",
      },
    }),
    requestId,
  );
};

/** Redact emails and long opaque tokens before an error message reaches logs. */
const describeError = (cause: unknown): string => {
  const error = Predicate.isError(cause) ? cause : undefined;
  const text = error ? `${error.name}: ${error.message}` : String(cause);

  return text
    .replaceAll(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, "[email]")
    .replaceAll(/\b[A-Za-z0-9+/=_-]{32,}\b/g, "[redacted]")
    .slice(0, 500);
};

/**
 * Device identity must come from the verified mTLS handshake, never from a
 * caller-supplied header. Cloudflare exposes the certificate subject on
 * `request.cf`; a self-hosted reverse proxy terminates mTLS itself and
 * forwards the verified fields instead, which requires an explicit opt-in.
 */
const TRUST_DEVICE_IDENTITY_HEADERS = apiEnv.TRUST_DEVICE_IDENTITY_HEADERS === "1";
const TRUSTED_DEVICE_IDENTITY_PEERS = parseTrustedPeerAddresses(
  apiEnv.TRUSTED_DEVICE_IDENTITY_PEERS,
);
const EDGE_IDENTITY = TRUST_EDGE_ADDRESS ? { mode: "cloudfront" as const } : undefined;

/**
 * Build the API runtime for a host. The Cloudflare entry supplies the Workers
 * crypto/password layer; the Node entry supplies the scrypt layer. Everything
 * else (routing, auth, MDM, scheduled work) is shared.
 */
export const createApiRuntime = (
  cryptoLayer: CryptoLayer,
  options: {
    readonly cacheHandler?: boolean;
    /** Replace the single outbound Effect transport in tests or custom hosts. */
    readonly httpClientLayer?: Layer.Layer<HttpClient.HttpClient>;
    /**
     * Push transport supplied by the host. Omit it on the Cloudflare Worker to
     * keep the hosted relay; the Node entry passes direct HTTP/2 delivery so
     * each tenant's certificate is attached to its own push.
     */
    readonly apns?: ApnsService.Service;
    /**
     * Platform DNS resolver for webhook destinations. A Node process supplies
     * one backed by `node:dns`; the Worker omits it and falls back to DoH
     * because Workers have no resolver API.
     */
    readonly webhookAddressLookup?: WebhookAddressLookup;
  } = {},
) => {
  const httpClientLayer = options.httpClientLayer ?? FetchHttpClient.layer;
  // Built once per runtime. The relay transport is stateless and resolves the
  // request client from context, so it is safe to share across requests.
  const apns = resolveHostApns(options.apns, makeHostedApns);

  /**
   * One resolved-address policy for every webhook path: API create/test,
   * queued MDM delivery and scheduled maintenance retries. A host-supplied
   * resolver gets its own cache; the default Worker path shares the process
   * DoH cache.
   */
  const webhookDestination = makeWebhookDestinationPolicy({
    lookup: options.webhookAddressLookup,
    cache: options.webhookAddressLookup
      ? new WebhookDestinationCache()
      : defaultWebhookDestinationCache,
  });

  // A Node process serves many requests from one runtime, so rebuilding the
  // service graph per request would create a new MySQL pool every time. The
  // Cloudflare entry keeps the per-request build: Workers forbid reusing I/O
  // objects (including a MySQL socket) across request contexts.
  const handlers = new WeakMap<Env, ReturnType<typeof getAppHandler>>();

  // Readiness uses one database layer per binding set instead of assembling a
  // new one per poll. The layer object is created once; the probe itself is
  // memoised below, so a healthy database is not re-queried on every
  // load-balancer poll.
  const databaseLayers = new WeakMap<Env, ReturnType<typeof databaseLayer>>();

  const databaseLayerFor = (env: Env): ReturnType<typeof databaseLayer> => {
    let layer = databaseLayers.get(env);

    if (!layer) {
      layer = databaseLayer(env);
      databaseLayers.set(env, layer);
    }

    return layer;
  };

  const readinessProbes = new WeakMap<Env, ReadinessProbes>();

  const readinessProbesFor = (env: Env): ReadinessProbes => {
    let probes = readinessProbes.get(env);

    if (!probes) {
      probes = createReadinessProbes();
      readinessProbes.set(env, probes);
    }

    return probes;
  };

  // The deployment identity is database-backed and shared by every request.
  // Cache the resolved identity only for a host that also caches its graph
  // (the Node process); a Worker must not share a MySQL connection across
  // requests.
  const deploymentIdentities = new WeakMap<Env, Promise<DeploymentIdentityRuntime | undefined>>();

  const resolveDeploymentIdentity = (env: Env) => {
    if (hostedDeployment) return Promise.resolve(undefined);

    if (options.cacheHandler) {
      const cached = deploymentIdentities.get(env);

      if (cached) return cached;
    }

    const resolved = Effect.runPromise(
      Effect.option(
        Effect.gen(function* () {
          const db = yield* Db;

          return yield* ensureDeploymentIdentity(db, { authSecret: env.AUTH_SECRET });
        }).pipe(
          Effect.provide(Db.layer),
          Effect.provide(databaseLayerFor(env)),
          // Identity is an optimisation for analytics and signing; a slow
          // database must not hold up a request or readiness probe.
          Effect.timeoutOption(2_000),
        ),
      ),
    )
      .then((option) => {
        const identity = Option.getOrUndefined(Option.flatten(option));

        if (!identity)
          console.warn(
            "Deployment identity is unavailable; this request falls back to the platform deployment id.",
          );
        else if (!identity.canSign && !reportedUnsealedDeploymentIdentity) {
          reportedUnsealedDeploymentIdentity = true;
          console.warn(
            "The deployment identity private key could not be opened with AUTH_SECRET; signed licence calls will fall back to the bearer until it is restored or the identity is rotated.",
          );
        }

        return identity;
      })
      .catch(() => undefined);

    if (options.cacheHandler) {
      deploymentIdentities.set(env, resolved);
      void resolved.then((identity) => {
        // A database blip or an unsealed key must be retried, not cached for
        // the lifetime of the process.
        if (!identity || !identity.canSign) deploymentIdentities.delete(env);
      });
    }

    return resolved;
  };

  // A cached handler keeps one graph (and its request-bound I/O) for the
  // process lifetime, so it can own one delivery queue. A Worker rebuilds per
  // request and must let each graph build its own queue. Construct the runtime
  // lazily so hosts that never reach the API graph never allocate a queue.
  const deliveryRuntime = hostedBackgroundDeliveryRuntime(options.cacheHandler === true);
  let backgroundDelivery: Promise<BackgroundDeliveryService> | undefined;
  const deliveryQueue = (): Promise<BackgroundDeliveryService> | undefined =>
    deliveryRuntime
      ? (backgroundDelivery ??= deliveryRuntime.runPromise(BackgroundDelivery))
      : undefined;

  const appHandler = async (env: Env, deploymentIdentity?: DeploymentIdentityRuntime) => {
    const delivery = await deliveryQueue();

    if (!options.cacheHandler)
      return getAppHandler(
        env,
        cryptoLayer,
        httpClientLayer,
        delivery,
        apns,
        webhookDestination,
        deploymentIdentity,
      );

    let handler = handlers.get(env);

    if (!handler) {
      handler = getAppHandler(
        env,
        cryptoLayer,
        httpClientLayer,
        delivery,
        apns,
        webhookDestination,
        deploymentIdentity,
      );
      handlers.set(env, handler);
    }

    return handler;
  };

  return {
    async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
      const requestId = resolveRequestId(request);
      const startedAt = Date.now();
      const pathname = new URL(request.url).pathname;
      // One bounded label for metrics; the raw path never becomes a label.
      const route = routeClassForPath(pathname);

      const trace = telemetry.beginRequest({
        method: request.method,
        route,
        traceparent: request.headers.get("traceparent"),
      });

      if (!apiEnv.POSTHOG_KEY) reportMissingPostHogKey();

      // Only routes whose analytics or self-hosted billing need the identity
      // touch MySQL. In particular /api/metrics and liveness stay database-free.
      const needsDeploymentIdentity =
        (pathname === "/api/ready" && request.method === "GET") ||
        shouldTrackApiRequest(pathname, request.method);
      const deploymentIdentity = needsDeploymentIdentity
        ? await resolveDeploymentIdentity(env)
        : undefined;

      const analytics = createRequestAnalytics({
        key: apiEnv.POSTHOG_KEY,
        host: apiEnv.POSTHOG_HOST,
        environment: apiEnv.POSTHOG_ENVIRONMENT,
        release: version,
        deploymentId: deploymentIdentity?.deploymentId ?? deploymentId(env),
        requestId,
        method: request.method,
        path: pathname,
        headers: request.headers,
        errorSampleRate: apiEnv.POSTHOG_ERROR_SAMPLE_RATE ?? 1,
        maxErrorsPerMinute: apiEnv.POSTHOG_ERROR_MAX_EVENTS_PER_MINUTE ?? 20,
      });

      let response: Response;
      let uncaught: unknown;

      try {
        const limited = await Effect.runPromise(
          checkRateLimit(request).pipe(Effect.provide(rateLimiterLayer(env))),
        );
        const uploadLimited = isWindowsDiagnosticsUpload(request)
          ? await Effect.runPromise(checkWindowsDiagnosticsUploadRateLimit(request))
          : undefined;
        const effectiveLimit = limited.limited ? limited : uploadLimited;

        if (effectiveLimit?.limited) {
          response = rateLimitResponse(effectiveLimit, requestId);
        } else if (uploadLimited && windowsDiagnosticsContentLengthTooLarge(request)) {
          response = errorResponse(413, requestId, {
            error: "payload_too_large",
            message:
              "Diagnostic archives must be " +
              Math.floor(WINDOWS_DIAGNOSTICS_MAX_BYTES / 1024 / 1024) +
              " MB or smaller.",
          });
        } else if (
          (pathname === "/api/health" || pathname === "/health") &&
          request.method === "GET"
        ) {
          // Liveness must not build the service layer or touch MySQL.
          response = new Response("ok", {
            status: 200,
            headers: {
              "content-type": "text/plain; charset=utf-8",
              "cache-control": "no-store",
            },
          });
        } else if (pathname === "/api/ready" && request.method === "GET") {
          response = await readinessResponse(
            env,
            requestId,
            databaseLayerFor(env),
            readinessProbesFor(env),
            deploymentIdentity,
          );
        } else if (pathname === "/api/metrics" && request.method === "GET") {
          // Handled before the Effect router: it needs no database, no auth
          // machinery and no service layer, so a scrape stays cheap.
          response = metricsResponse(request);
        } else {
          const deviceRequest = new Request(request, {
            headers: deviceIdentityHeaders(request, {
              trustIdentityHeaders: TRUST_DEVICE_IDENTITY_HEADERS,
              trustedPeers: TRUSTED_DEVICE_IDENTITY_PEERS,
              trustForwarded: TRUST_PROXY_HEADERS,
              edge: EDGE_IDENTITY,
            }),
          });

          // The root span becomes the parent of every span the handler creates
          // (including `@effect/sql` query spans), which is what makes the
          // trace ids on the log line join up. The context is built from typed
          // keys, so a request service added to the router without being
          // supplied here fails to compile.
          const requestContext = makeRequestContext({
            analytics,
            softwareUpdate: softwareUpdateRequestService(ctx),
            backgroundDelivery: backgroundDeliveryKeepAlive(ctx),
            loginAttempts: loginAttemptBackground(ctx),
            parentSpan: Option.fromUndefinedOr(trace?.span),
          });

          const handler = await appHandler(env, deploymentIdentity);
          response = await handler.handler(deviceRequest, requestContext);
        }
      } catch (error) {
        uncaught = error;
        response = errorResponse(500, requestId, {
          error: "internal_error",
          message: "Internal Server Error",
        });
      }

      const errorTag = uncaught ? "UncaughtError" : await readErrorTag(response);
      const durationMs = Math.max(0, Date.now() - startedAt);

      // Closing the root span also records the request and MDM-outcome
      // metrics; the returned children are the trace's timing breakdown.
      const childSpans = trace
        ? telemetry.finishRequest(trace, { status: response.status, durationMs, errorTag })
        : [];

      if (shouldLogRequest(pathname, response.status)) {
        const summary = telemetry.summariseSpans(childSpans);

        logRequest({
          requestId,
          method: request.method,
          path: pathname,
          status: response.status,
          durationMs,
          tenantId: tenantIdFromPath(pathname),
          traceId: trace?.traceId,
          spanId: trace?.spanId,
          // Only include the breakdown when there is something to show; a
          // request with no children keeps the line as small as before.
          spans: summary.spans.length > 0 ? summary.spans : undefined,
          spanCount: summary.spanCount > 0 ? summary.spanCount : undefined,
          errorTag,
          error: uncaught ? describeError(uncaught) : undefined,
        });
      }

      // PostHog product analytics. Paths are recorded without query strings and
      // no bodies, cookies, headers or email addresses leave the Worker.
      if (shouldTrackApiRequest(pathname, request.method)) {
        const tenantId = tenantIdFromPath(pathname);

        const properties: AnalyticsProperties = {
          status: response.status,
          duration_ms: durationMs,
          outcome:
            response.status >= 500
              ? "server_error"
              : response.status >= 400
                ? "client_error"
                : "ok",
        };

        if (tenantId) properties.tenant_id = tenantId;

        if (errorTag) properties.error_tag = errorTag;

        analytics.capture("api_request", properties);
        const conversion = authEventForRequest(pathname, request.method, response.status);

        if (conversion === "auth_signed_in" || conversion === "auth_sso_signed_in") {
          const outcome = await authOutcomeFromResponse(response);

          if (outcome === "pending")
            analytics.capture("auth_mfa_pending", { status: response.status });
          else if (outcome !== undefined)
            analytics.capture(conversion, { status: response.status });
        } else if (conversion) {
          analytics.capture(conversion, { status: response.status });
        }
      }

      // PostHog error tracking is opt-in via POSTHOG_KEY. Only uncaught failures
      // and 5xx responses are eligible; sampling and a per-isolate cap prevent
      // an outage from flooding the provider.
      if (shouldReportError(response.status, uncaught !== undefined)) {
        const properties: AnalyticsProperties = { status: response.status };

        if (errorTag) properties.error_tag = errorTag;

        analytics.captureError(
          uncaught ?? new Error(`${request.method} ${pathname} responded ${response.status}`),
          properties,
        );
      }

      if (analytics.enabled) ctx.waitUntil(analytics.flush());

      response = withSessionPresence(response, {
        sessionCookieName: sessionCookie,
        secure: new URL(request.url).protocol === "https:",
      });

      // A successful revoke/credential/email change must not leave a warm shell
      // that can paint for another five minutes. Clearing the pair forces the
      // next navigation through bootstrap, which is authoritative.
      if (clearsSsrShell(request)) response = withClearedSsrShell(response);

      if (pathname.startsWith("/api/")) response = withDefaultNoStore(response);

      // /api, /mdm and /scim are published as Workers routes so browser and
      // device traffic reaches this Worker without the website hop. Those
      // responses no longer inherit the website's hardening set; apply the
      // entries that matter for a payload here.
      response = withApiSecurityHeaders(request, response);

      return withRequestId(response, requestId);
    },

    /**
     * Cron entrypoint. The daily trigger runs maintenance (which also drains the
     * transactional-email outbox and prunes it), tenant backups and a directory
     * sweep. The hourly trigger drains the outbox and sweeps due Entra directory
     * syncs, so mail retries do not wait for the daily window. The same functions
     * are exported from `@mattrax/enterprise-backend` so a self-hosted Enterprise
     * deployment can run them from its own scheduler.
     */
    async scheduled(
      controller: ScheduledController,
      env: Env,
      ctx: ExecutionContext,
    ): Promise<void> {
      // A trigger that is not one of the shared constants fails the event so a
      // config typo is visible in Workers Logs instead of looking like a
      // successful tick that did no work.
      const trigger = scheduledTriggerFor(controller.cron);

      const graphConfigured = Boolean(env.AZURE_CLIENT_ID && env.AZURE_CLIENT_SECRET);

      const observeJob = <A>(
        label: string,
        job: Effect.Effect<A, unknown, Db | HttpClient.HttpClient>,
        onSuccess: (value: A) => void = () => {},
      ) =>
        job.pipe(
          Effect.matchCause({
            onFailure: (cause) =>
              Effect.sync(() => {
                console.error(label, cause);
              }),
            onSuccess: (value) =>
              Effect.sync(() => {
                onSuccess(value);
              }),
          }),
        );

      // The hourly trigger drains queued transactional mail and sweeps due
      // directory syncs (Entra needs Graph app credentials; Google works with
      // tenant credentials even when the deployment has no service account).
      // The outbox runs even without Graph so a retry does not wait for the
      // daily job.
      if (trigger === "hourly") {
        if (!graphConfigured)
          console.log("Scheduled Entra directory sync skipped: Microsoft Graph is not configured");

        const jobs = [
          observeJob(
            "Scheduled origin certificate check failed",
            serverCertificateJob(),
            (result) => {
              if (result.checked)
                console.log("Scheduled origin certificate check complete", result.state.level);
            },
          ),
          observeJob("Scheduled email outbox drain failed", emailOutboxJob(env), (result) => {
            console.log("Scheduled email outbox drain complete", result);
          }),
          observeJob(
            "Scheduled deployment heartbeat failed",
            Effect.gen(function* () {
              const db = yield* Db;
              const identity = yield* scheduledDeploymentIdentity(db, env);

              yield* reportDeploymentHeartbeat(env, identity);
            }),
            () => {
              console.log("Scheduled deployment heartbeat complete");
            },
          ),
          observeJob("Scheduled dashboard reports failed", dashboardReportsJob(env), (result) => {
            if (result.queued > 0 || result.failed > 0)
              console.log("Scheduled dashboard reports complete", result);
          }),
          observeJob(
            "Scheduled tenant job sweep failed",
            runTenantJobSweep({ authSecret: apiEnv.AUTH_SECRET }).pipe(
              Effect.provideService(R2, R2.make(storageBucketFor(env))),
            ),
            (result) => {
              if (result.tenantJobsClaimed > 0 || result.tenantJobsRecovered > 0)
                console.log("Scheduled tenant job sweep complete", result);
            },
          ),
          observeJob(
            "Scheduled restricted software notifications failed",
            restrictedSoftwareNotificationsJob(env, webhookDestination),
            (result) => {
              if (result.notified > 0)
                console.log("Scheduled restricted software notifications complete", result);
            },
          ),
          observeJob(
            "Scheduled endpoint security notifications failed",
            securityNotificationsJob(env, webhookDestination),
            (result) => {
              if (result.detections > 0 || result.unhealthy > 0)
                console.log("Scheduled endpoint security notifications complete", result);
            },
          ),
          ...(graphConfigured
            ? [
                observeJob(
                  "Scheduled Entra directory sync failed",
                  entraSyncJob(env, apns),
                  (result) => {
                    console.log("Scheduled Entra directory sync complete", result);
                  },
                ),
              ]
            : []),
          observeJob(
            "Scheduled Entra compliance reporting failed",
            entraComplianceJob(env),
            (result) => {
              if (result.due > 0)
                console.log("Scheduled Entra compliance reporting complete", result);
            },
          ),
          observeJob(
            "Scheduled Google directory sync failed",
            googleSyncJob(env, apns),
            (result) => {
              console.log("Scheduled Google directory sync complete", result);
            },
          ),
        ];
        const hourly = runScheduledJobs(
          jobs,
          scheduledRuntimeLayer(databaseLayerFor(env), httpClientLayer),
        );
        const runtimeContext: RuntimeExecutionContext = ctx;
        const signal = runtimeContext.signal;

        ctx.waitUntil(
          Effect.runPromiseExit(hourly, { signal }).then((exit) => {
            if (Exit.isFailure(exit)) console.error("Scheduled hourly runtime failed", exit.cause);
          }),
        );

        return;
      }

      const mailer = resolveMailer(env);

      // The onboarding emails keep their founder persona on the hosted default;
      // a deployment that verified its own sender must use it instead.
      const onboardingFrom =
        mailer.sender.email === DEFAULT_EMAIL_FROM.email ? undefined : mailer.sender;

      // Queued delivery failures are retried by the outbox. The notifier only
      // has to enqueue one message per recipient; a maintenance retry of the
      // same threshold/day dedupes through the outbox key.
      const notifyCredentialExpiry = (notification: CredentialExpiryNotification) =>
        Effect.gen(function* () {
          if (notification.recipients.length === 0) {
            yield* Effect.logWarning("Credential expiry email skipped: no owner/admin recipients", {
              organizationId: notification.organizationId,
              threshold: notification.threshold,
            });

            return;
          }

          const db = yield* Db;
          const message = credentialExpiryEmail(notification, { origin: apiEnv.ORIGIN });

          yield* Effect.forEach(
            notification.recipients,
            (recipient) =>
              sendTransactionalEmail({
                db,
                email: mailer.transport,
                template: "credential_expiry",
                recipient: recipient.email,
                organizationId: notification.organizationId,
                dedupeKey: `credential_expiry:${notification.organizationId}:${
                  notification.threshold
                }:${notification.day}:${recipient.email.toLowerCase()}`,
                message: {
                  // One message per recipient so admins never see each other.
                  to: recipient.email,
                  from: mailer.sender,
                  subject: message.subject,
                  text: message.text,
                  html: message.html,
                },
              }),
            { concurrency: 2, discard: true },
          );
        });

      const storage = storageBucketFor(env);

      const daily = Effect.gen(function* () {
        const db = yield* Db;
        const deploymentIdentity = yield* scheduledDeploymentIdentity(db, env);
        const cronBilling = apiEnv.SERVICES_TOKEN
          ? makeServicesBillingService({
              url: services.origin,
              token: apiEnv.SERVICES_TOKEN,
              origin: env.ORIGIN,
            })
          : remoteBillingConfig()
            ? makeRemoteBillingService({
                ...remoteBillingConfig()!,
                origin: env.ORIGIN,
                ...(deploymentIdentity ? { identity: deploymentIdentity } : {}),
              })
            : undefined;

        yield* reportLicenseUsage(db, env, deploymentIdentity).pipe(
          Effect.catch((error) =>
            Effect.logWarning("Scheduled licence usage report failed", { error }),
          ),
        );

        // Maintenance is allowed to fail without skipping backups: a broken
        // retention query must not leave the fleet without a recent bundle.
        // Compose the standard sweep set explicitly. A deployment with only
        // some dependencies can pass an ordered subset here; this job has the
        // full Enterprise database and Cloud bindings, so it runs every sweep.
        const maintenance = yield* Effect.exit(
          runMaintenanceSweeps(ALL_MAINTENANCE_SWEEPS, {
            staleDeviceDays: apiEnv.MAINTENANCE_STALE_DEVICE_DAYS,
            auditRetentionDays: apiEnv.MAINTENANCE_AUDIT_RETENTION_DAYS,
            windowsFailureRetentionDays,
            // Outbound webhook retries need the same secret used to seal endpoint
            // secrets; retention/pruning runs regardless.
            webhookAuthSecret: apiEnv.AUTH_SECRET,
            webhookDestination,
            authSecret: apiEnv.AUTH_SECRET,
            notifyCredentialExpiry,
            // Review the public origin certificate as part of the daily run too;
            // the hourly trigger normally owns the frequent probe.
            serverCertificateOrigin: apiEnv.ORIGIN,
            // Report mail uses the same verified sender as the rest of the
            // deployment's transactional mail.
            reportEmailFrom: mailer.sender,
            // Queued transactional mail is drained here as well as by the
            // hourly trigger; without a transport the rows stay pending.
            email: mailer.transport,
            emailOutboxConcurrency: apiEnv.MAINTENANCE_EMAIL_OUTBOX_CONCURRENCY,
            emailOutboxMaxAttempts: apiEnv.MAINTENANCE_EMAIL_OUTBOX_MAX_ATTEMPTS,
            // Nightly usage report. The services deployment reconciles paid
            // seats and retries a lost report in its own sweep.
            billing: cronBilling ? { reportUsage: cronBilling.reportUsage } : undefined,
          }).pipe(Effect.provideService(R2, R2.make(storage))),
        );

        if (Exit.isFailure(maintenance))
          console.error("Scheduled maintenance failed", maintenance.cause);
        else console.log("Scheduled maintenance complete", maintenance.value);

        // A queued consent revocation is the durable journal for a provider
        // call that outlived its request. Retry any entry with no terminal
        // audit row; a Graph outage is recorded as a terminal failure and the
        // operator can retry by unlinking again.
        const consentCleanup = yield* Effect.exit(
          runEntraConsentCleanupSweep({ revokeEntraConsent: entraConsentRevoker(env) }),
        );

        if (Exit.isFailure(consentCleanup))
          console.error("Entra consent reconciliation failed", consentCleanup.cause);

        // Refresh the versioned software-catalogue feed. This is independent of
        // maintenance: a failed Homebrew/Installomator fetch keeps the last
        // known releases and is recorded as a failed run, so the dashboard can
        // show them as stale rather than claiming they are current.
        const catalogueFeed = yield* Effect.exit(
          Effect.gen(function* () {
            const client = yield* HttpClient.HttpClient;

            return yield* refreshCatalogueReleases({ db, httpClient: client });
          }),
        );

        if (Exit.isFailure(catalogueFeed))
          console.error("Scheduled catalogue feed refresh failed", catalogueFeed.cause);
        else
          console.log("Scheduled catalogue feed refresh complete", {
            status: catalogueFeed.value.status,
            titles: catalogueFeed.value.titles,
            releases: catalogueFeed.value.releases,
            failures: catalogueFeed.value.failures,
          });

        // Onboarding email runs after maintenance. The welcome sweep is a
        // bounded backstop for a lost verification hook; the one-week follow-up
        // is disabled by `MAINTENANCE_ONBOARDING_EMAILS=false`. Neither can
        // abort the rest of the daily job.
        const onboarding = yield* Effect.exit(
          Effect.gen(function* () {
            const welcome = yield* runWelcomeEmailSweep({
              db,
              email: mailer.transport,
              origin: apiEnv.ORIGIN,
              replyTo: onboardingReplyTo(),
              supportEmail: onboardingSupportEmail(),
              branding: onboardingBranding,
              from: onboardingFrom,
            });

            const followUp = onboardingEmailsEnabled()
              ? yield* runOnboardingEmails({
                  db,
                  email: mailer.transport,
                  origin: apiEnv.ORIGIN,
                  replyTo: onboardingReplyTo(),
                  supportEmail: onboardingSupportEmail(),
                  from: onboardingFrom,
                  followUpDays: apiEnv.MAINTENANCE_ONBOARDING_FOLLOW_UP_DAYS ?? 7,
                  windowDays: apiEnv.MAINTENANCE_ONBOARDING_WINDOW_DAYS ?? 7,
                  cooldownDays: apiEnv.MAINTENANCE_ONBOARDING_COOLDOWN_DAYS ?? 7,
                  since: onboardingSince,
                })
              : null;

            return { welcome, followUp };
          }),
        );

        if (Exit.isFailure(onboarding))
          console.error("Scheduled onboarding email failed", onboarding.cause);
        else console.log("Scheduled onboarding email complete", onboarding.value);

        // Tenant backups run after maintenance, bounded and failure-isolated per
        // tenant. `MAINTENANCE_BACKUP_RETENTION_DAYS=0` keeps runs indefinitely.
        const backups = yield* Effect.exit(
          runScheduledBackups(db, {
            retentionDays: apiEnv.MAINTENANCE_BACKUP_RETENTION_DAYS,
            concurrency: apiEnv.MAINTENANCE_BACKUP_CONCURRENCY,
          }).pipe(Effect.provideService(R2, R2.make(storage))),
        );

        // Entra directory sync runs last, also bounded and failure-isolated per
        // tenant. Without Graph credentials the sweep is a no-op. The same
        // callback as the hourly sweep re-derives linked groups and wakes their
        // devices, so memberships written by this tick converge immediately.
        const refreshMemberships = makeMembershipRefresher(db, env, apns);

        const entra = yield* Effect.exit(
          entraSyncEffect(db, env, apiEnv.MAINTENANCE_ENTRA_SYNC_CONCURRENCY, refreshMemberships),
        );

        // Google runs after Entra, also bounded and failure-isolated. It skips
        // tenants with no tenant or deployment credentials.
        const google = yield* Effect.exit(
          googleSyncEffect(db, env, apiEnv.MAINTENANCE_GOOGLE_SYNC_CONCURRENCY, refreshMemberships),
        );

        return { maintenance, onboarding, catalogueFeed, backups, entra, google };
      }).pipe(Effect.provide(scheduledRuntimeLayer(databaseLayerFor(env), httpClientLayer)));

      if (!graphConfigured)
        console.log("Scheduled Entra directory sync skipped: Microsoft Graph is not configured");

      const runtimeContext: RuntimeExecutionContext = ctx;
      const signal = runtimeContext.signal;

      ctx.waitUntil(
        Effect.runPromiseExit(daily, { signal }).then((exit) => {
          if (Exit.isFailure(exit)) {
            console.error("Scheduled daily job failed", exit.cause);

            return;
          }

          const { backups, entra, google } = exit.value;

          if (Exit.isFailure(backups))
            console.error("Scheduled tenant backups failed", backups.cause);
          else console.log("Scheduled tenant backups complete", backups.value);

          if (Exit.isFailure(entra))
            console.error("Scheduled Entra directory sync failed", entra.cause);
          else console.log("Scheduled Entra directory sync complete", entra.value);

          if (Exit.isFailure(google))
            console.error("Scheduled Google directory sync failed", google.cause);
          else console.log("Scheduled Google directory sync complete", google.value);
        }),
      );
    },
  };
};
