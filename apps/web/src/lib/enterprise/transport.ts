import {
  AccountId,
  RequestId,
  AttributeId,
  ConnectionId,
  DashboardId,
  FleetMigrationId,
  GroupId,
  InvitationId,
  MigrationEntryId,
  PolicyId,
  ReportId,
  RoleId,
  SessionId,
  TenantId,
  UserId,
  ViewId,
  WebhookDeliveryId,
  WebhookId,
  WidgetId,
} from "@mattrax/crypto";
import { Context, Effect, Option, Schema } from "effect";
import {
  HttpBody,
  HttpClient,
  HttpClientRequest,
  HttpClientResponse,
  HttpMethod,
} from "effect/http";
import { createClientCache } from "./client-cache";
import { HttpApiClient } from "effect/http-api";
import { approvalHeaders } from "~/lib/approval-retry";
import type { ApprovalRetryInput } from "~/lib/approval-retry";
import { webHttpClientLayer } from "~/lib/web-http";
import { enterpriseSecurityHeaders } from "~/lib/enterprise-headers";
import { resolveTenantId } from "~/lib/tenant";
import type { TenantRoutingDirectory } from "~/lib/tenant";
import type { StepUpAction } from "~/lib/step-up-bus";
import { getRequestEvent, isServer } from "@solidjs/web";
import { runGuarded } from "~/lib/guarded-call";
import {
  ApprovalRequired,
  EnterpriseBadRequest,
  StepUpRequired,
  fleetMigrationHttpApi,
  makeEnterpriseClient,
  patchPolicyHttpApi,
  restrictedSoftwareHttpApi,
  scriptHttpApi,
  securityHttpApi,
} from "@mattrax/enterprise-domain/client";
import type { DeviceSearchQuery } from "@mattrax/enterprise-domain/client";

type RouteParam = string | undefined;

/** The headers and origin for one request, scoped to the calling fiber. */
type EnterpriseRequestHeadersService = {
  readonly headers: Readonly<Record<string, string>>;
  readonly origin?: string;
};

const EMPTY_REQUEST_HEADERS: EnterpriseRequestHeadersService = { headers: {} };

/**
 * Request headers travel through the fiber context rather than the client
 * options. A cached client is shared by every call, but a call's cookie and
 * step-up grant must never leak into a concurrent one.
 */
const EnterpriseRequestHeaders = Context.Reference<EnterpriseRequestHeadersService>(
  "@mattrax/web/EnterpriseRequestHeaders",
  { defaultValue: () => EMPTY_REQUEST_HEADERS },
);

/**
 * Apply the current fiber's headers (and CSRF/origin) to every request.
 *
 * The request runs inside the fiber `endpointWith` scopes, so reading the
 * reference here needs no provider argument and cannot silently omit the
 * caller's cookie or step-up grant.
 */
const withRequestHeaders = (transport: HttpClient.HttpClient): HttpClient.HttpClient =>
  HttpClient.make((request, _url, _signal, fiber) => {
    const current = fiber.getRef(EnterpriseRequestHeaders);

    return transport.execute(
      HttpClientRequest.setHeaders(request, {
        ...current.headers,
        ...enterpriseSecurityHeaders(request.method, current.origin),
      }),
    );
  });

/**
 * One constructed client per resolved transport and base URL. Headers are not
 * part of the cache key because they are not baked into the client: the
 * transport wrapper reads them per request from the fiber context.
 *
 * Keying on the resolved transport (which `webHttpClientLayer` now supplies
 * as a module singleton, and test layers supply as a constant) means a client
 * can never outlive the transport it was built for. A layer that creates a
 * fresh stateful transport per provide simply misses the cache rather than
 * reusing request #1's state.
 */
const enterpriseClientCache = createClientCache();
const scriptClientCache = createClientCache();
const migrationClientCache = createClientCache();
const restrictedSoftwareClientCache = createClientCache();
const securityClientCache = createClientCache();
const patchPolicyClientCache = createClientCache();

type EndpointPromise<A, E> = Promise<A> & { readonly __error?: E };

type EnterpriseApiClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseApi"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseDashboard"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseVppUser"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseApplication"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseSoftwareCatalogue"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseGroup"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseDeviceView"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseDeviceHandover"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseWindows"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseOnboarding"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseApproval"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseJob"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseSchool"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseSelfService"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseSelfServiceEntry"];

type EnterpriseAccountClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseAccount"];

type EnterpriseAttributeClient = Effect.Success<
  ReturnType<typeof clientEffect>
>["EnterpriseAttribute"];

type EnterpriseDashboardClient = Effect.Success<
  ReturnType<typeof clientEffect>
>["EnterpriseDashboard"];

type EnterpriseIdentityClient = Effect.Success<
  ReturnType<typeof clientEffect>
>["EnterpriseIdentity"];

type EnterpriseUserClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseUser"];

type EnterpriseListClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseList"];

type EnterpriseWindowsClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseWindows"];

type EnterpriseSoftwareUpdateClient = Effect.Success<
  ReturnType<typeof clientEffect>
>["EnterpriseSoftwareUpdate"];

type EnterpriseOsPolicyClient = Effect.Success<
  ReturnType<typeof clientEffect>
>["EnterpriseOsPolicy"];

type EnterpriseCutoverClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseCutover"];

type EnterpriseSoftwareComplianceClient = Effect.Success<
  ReturnType<typeof clientEffect>
>["SoftwareComplianceApi"];

type ScriptApiClient = Effect.Success<ReturnType<typeof scriptClientEffect>>["ScriptApi"];

/**
 * Migration cohorts are their own HttpApi, like scripts, so the main contract's
 * generated client type stays within TypeScript's declaration-size limit.
 */
const migrationClientEffect = (context: EnterpriseRequestContext = {}) => {
  // Resolve the origin while the SSR request context is still current; the
  // effect below may run on a different tick.
  const baseUrl = clientBaseUrl(context);

  return Effect.map(HttpClient.HttpClient, (transport) =>
    migrationClientCache(transport, baseUrl, () =>
      Effect.runSync(
        HttpApiClient.make(fleetMigrationHttpApi, {
          baseUrl,
          transformClient: withRequestHeaders,
        }).pipe(Effect.provideService(HttpClient.HttpClient, transport)),
      ),
    ),
  );
};

type FleetMigrationApiClient = Effect.Success<
  ReturnType<typeof migrationClientEffect>
>["FleetMigration"];

const routeIdKinds = {
  tenantId: TenantId,
  accountId: AccountId,
  dashboardId: DashboardId,
  webhookId: WebhookId,
  migrationId: FleetMigrationId,
  reportId: ReportId,
  userId: UserId,
  attributeId: AttributeId,
  approvalId: RequestId,
  viewId: ViewId,
  widgetId: WidgetId,
  entryId: MigrationEntryId,
  deliveryId: WebhookDeliveryId,
  invitationId: InvitationId,
  policyId: PolicyId,
  roleId: RoleId,
  connectionId: ConnectionId,
  groupId: GroupId,
  sessionId: SessionId,
} as const;

type RouteValue<N extends string> = N extends keyof typeof routeIdKinds
  ? ReturnType<(typeof routeIdKinds)[N]["fromParam"]>
  : string;

const required = <N extends string>(value: RouteParam, name: N): RouteValue<N> => {
  if (!value) throw new EnterpriseBadRequest({ message: `Missing ${name}` });

  // Tenant routes carry the canonical slug; the API addresses tenants by id.
  const resolved = name === "tenantId" ? (resolveTenantId(value) ?? value) : value;
  return resolved as RouteValue<N>;
};

/**
 * Build the API path for a device CSV download. Route segments are normally
 * slugs, so resolve the tenant before building the URL. The directory argument
 * exists for tests and callers that already hold a routing snapshot.
 */
const deviceExportPath = (
  tenantId: RouteParam,
  query: DeviceSearchQuery = {},
  directory?: TenantRoutingDirectory,
) => {
  const id = directory ? resolveTenantId(tenantId, directory) : required(tenantId, "tenantId");

  if (!id) throw new EnterpriseBadRequest({ message: "Missing tenantId" });

  const params = new URLSearchParams();

  for (const [key, value] of Object.entries(query))
    if (value !== undefined) params.set(key, String(value));

  const suffix = params.toString();

  return `/api/v1/tenants/${encodeURIComponent(id)}/devices/export${suffix ? "?" + suffix : ""}`;
};

const enterpriseRequestOrigin = (context: EnterpriseRequestContext = {}) => {
  const event = requestEventOf(context);

  return event ? new URL(event.request.url).origin : undefined;
};

/** Origin-relative on the server so the request's own host is used. */
const clientBaseUrl = (context: EnterpriseRequestContext = {}) => {
  const event = requestEventOf(context);

  return event ? new URL("/", event.request.url).toString() : (globalThis.location?.origin ?? "/");
};

const clientEffect = (context: EnterpriseRequestContext = {}) => {
  const baseUrl = clientBaseUrl(context);

  return Effect.map(HttpClient.HttpClient, (transport) =>
    enterpriseClientCache(transport, baseUrl, () =>
      Effect.runSync(
        makeEnterpriseClient({ baseUrl, transformClient: withRequestHeaders }).pipe(
          Effect.provideService(HttpClient.HttpClient, transport),
        ),
      ),
    ),
  );
};

/**
 * Scripts are their own HttpApi so the main contract's generated client type
 * stays within TypeScript's declaration-size limit.
 */
const scriptClientEffect = (context: EnterpriseRequestContext = {}) => {
  const baseUrl = clientBaseUrl(context);

  return Effect.map(HttpClient.HttpClient, (transport) =>
    scriptClientCache(transport, baseUrl, () =>
      Effect.runSync(
        HttpApiClient.make(scriptHttpApi, { baseUrl, transformClient: withRequestHeaders }).pipe(
          Effect.provideService(HttpClient.HttpClient, transport),
        ),
      ),
    ),
  );
};

/** Patch policies are their own contract for the same declaration-size reason. */
const patchPolicyClientEffect = (context: EnterpriseRequestContext = {}) => {
  const baseUrl = clientBaseUrl(context);

  return Effect.map(HttpClient.HttpClient, (transport) =>
    patchPolicyClientCache(transport, baseUrl, () =>
      Effect.runSync(
        HttpApiClient.make(patchPolicyHttpApi, {
          baseUrl,
          transformClient: withRequestHeaders,
        }).pipe(Effect.provideService(HttpClient.HttpClient, transport)),
      ),
    ),
  );
};

/** Restricted software is its own contract for the same declaration-size reason. */
const restrictedSoftwareClientEffect = (context: EnterpriseRequestContext = {}) => {
  const baseUrl = clientBaseUrl(context);

  return Effect.map(HttpClient.HttpClient, (transport) =>
    restrictedSoftwareClientCache(transport, baseUrl, () =>
      Effect.runSync(
        HttpApiClient.make(restrictedSoftwareHttpApi, {
          baseUrl,
          transformClient: withRequestHeaders,
        }).pipe(Effect.provideService(HttpClient.HttpClient, transport)),
      ),
    ),
  );
};

/** Endpoint security is its own contract for the same declaration-size reason. */
const securityClientEffect = (context: EnterpriseRequestContext = {}) => {
  const baseUrl = clientBaseUrl(context);

  return Effect.map(HttpClient.HttpClient, (transport) =>
    securityClientCache(transport, baseUrl, () =>
      Effect.runSync(
        HttpApiClient.make(securityHttpApi, {
          baseUrl,
          transformClient: withRequestHeaders,
        }).pipe(Effect.provideService(HttpClient.HttpClient, transport)),
      ),
    ),
  );
};

/**
 * Per-call request seams. Production callers omit both; tests provide a fake
 * transport and, for SSR header assertions, a request event. Unlike a module
 * mock this stays local to one call, so the shared module graph is unaffected.
 */
type EnterpriseRequestContext = {
  readonly transport?: typeof webHttpClientLayer;
  readonly event?: { readonly request: Request };
};

/** Solid's SSR event for this call, unless a test supplied one explicitly. */
const requestEventOf = (context: EnterpriseRequestContext) =>
  context.event ?? (isServer ? getRequestEvent() : undefined);

type EndpointStepUp = EnterpriseRequestContext & {
  /** The action this endpoint requires a recent step-up for. */
  readonly stepUp?: StepUpAction | false;
  /** Approval-page action name when it differs from the step-up action. */
  readonly approvalAction?: string;
};

const enterpriseRequestHeaders = (
  grant: string | undefined,
  approval: ApprovalRetryInput | undefined,
  context: EnterpriseRequestContext = {},
) => {
  const cookie = requestEventOf(context)?.request.headers.get("cookie");
  return {
    ...approvalHeaders(approval),
    ...(grant ? { "x-mattrax-step-up": grant } : {}),
    ...(cookie ? { cookie } : {}),
  };
};

/**
 * Every enterprise call (typed JSON endpoints and downloads) runs through the
 * shared guarded-call service, so approvals and step-up retries cannot drift
 * between this facade and the auth flows.
 */
const runEndpoint = <A>(
  attempt: (grant?: string, approval?: ApprovalRetryInput) => Promise<A>,
  options: EndpointStepUp = { stepUp: false },
): Promise<A> => runGuarded({ options, attempt });

function endpointWith<Client, A, E>(
  makeClient: (
    context: EnterpriseRequestContext,
  ) => Effect.Effect<Client, never, HttpClient.HttpClient>,
  call: (api: Client) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  const attempt = (grant?: string, approval?: ApprovalRetryInput) => {
    const effect = makeClient(options).pipe(
      Effect.flatMap((api) =>
        Effect.try({
          try: () => call(api),
          catch: (cause) =>
            cause instanceof EnterpriseBadRequest
              ? cause
              : new EnterpriseBadRequest({ message: "Invalid endpoint parameters" }),
        }).pipe(Effect.flatten),
      ),
    );

    // Headers are scoped to this call's fiber: a cached client is shared, but
    // its cookies and step-up grant never are.
    // SAFETY: the assertion restores the generic success type the client erases.
    return Effect.runPromise(
      effect.pipe(
        Effect.provideService(EnterpriseRequestHeaders, {
          headers: enterpriseRequestHeaders(grant, approval, options),
          origin: enterpriseRequestOrigin(options),
        }),
        Effect.provide(options.transport ?? webHttpClientLayer),
      ),
    ) as Promise<A>;
  };

  return runEndpoint(attempt, options) as EndpointPromise<A, E | EnterpriseBadRequest>;
}

const GuardedDownloadFailure = Schema.Union([StepUpRequired, ApprovalRequired]);
const decodeGuardedDownloadFailure = Schema.decodeUnknownOption(GuardedDownloadFailure);

type EnterpriseDownloadOptions = EndpointStepUp & {
  readonly method?: HttpMethod.HttpMethod;
  readonly body?: Schema.Json;
  readonly headers?: Readonly<Record<string, string>>;
};

const download = (
  path: string | (() => string),
  options: EnterpriseDownloadOptions = { stepUp: false },
): Promise<Response> =>
  runEndpoint((grant, approval) => {
    const effect = Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;
      const requestPath = yield* Effect.try({
        try: () => (typeof path === "function" ? path() : path),
        catch: (cause) =>
          cause instanceof EnterpriseBadRequest
            ? cause
            : new EnterpriseBadRequest({ message: "Invalid download parameters" }),
      });
      const method = options.method ?? "GET";
      const response = yield* client.execute(
        HttpClientRequest.make(method)(requestPath, {
          headers: {
            ...enterpriseRequestHeaders(grant, approval, options),
            ...options.headers,
            ...enterpriseSecurityHeaders(method, enterpriseRequestOrigin(options)),
          },
          ...(options.body === undefined ? {} : { body: HttpBody.jsonUnsafe(options.body) }),
        }),
      );

      if (response.status === 403) {
        const body = yield* response.json;
        const failure = Option.getOrUndefined(decodeGuardedDownloadFailure(body));

        if (failure) return yield* Effect.fail(failure);

        return Response.json(body, {
          status: response.status,
          headers: { ...response.headers },
        });
      }

      const web = Option.getOrUndefined(HttpClientResponse.toWeb(response));

      if (!web)
        return yield* Effect.fail(
          new EnterpriseBadRequest({ message: "The download transport returned no Web response" }),
        );

      return web;
    });

    return Effect.runPromise(effect.pipe(Effect.provide(options.transport ?? webHttpClientLayer)));
  }, options);

function endpoint<A, E>(
  call: (api: EnterpriseApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) =>
      Effect.map(clientEffect(context), (client) => ({
        ...client.EnterpriseApi,
        ...client.EnterpriseDashboard,
        ...client.EnterpriseVppUser,
        ...client.EnterpriseApplication,
        ...client.EnterpriseSoftwareCatalogue,
        ...client.EnterpriseGroup,
        ...client.EnterpriseDeviceView,
        ...client.EnterpriseDeviceHandover,
        ...client.EnterpriseWindows,
        ...client.EnterpriseOnboarding,
        ...client.EnterpriseApproval,
        ...client.EnterpriseJob,
        ...client.EnterpriseSchool,
        ...client.EnterpriseSelfService,
        ...client.EnterpriseSelfServiceEntry,
      })),
    call,
    options,
  );
}

function accountEndpoint<A, E>(
  call: (api: EnterpriseAccountClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseAccount),
    call,
    options,
  );
}

function attributeEndpoint<A, E>(
  call: (api: EnterpriseAttributeClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseAttribute),
    call,
    options,
  );
}

function dashboardEndpoint<A, E>(
  call: (api: EnterpriseDashboardClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseDashboard),
    call,
  );
}

function userEndpoint<A, E>(
  call: (api: EnterpriseUserClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseUser),
    call,
    options,
  );
}

function identityEndpoint<A, E>(
  call: (api: EnterpriseIdentityClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseIdentity),
    call,
    options,
  );
}

function softwareUpdateEndpoint<A, E>(
  call: (api: EnterpriseSoftwareUpdateClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseSoftwareUpdate),
    call,
  );
}

function osPolicyEndpoint<A, E>(
  call: (api: EnterpriseOsPolicyClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseOsPolicy),
    call,
    options,
  );
}

function softwareComplianceEndpoint<A, E>(
  call: (api: EnterpriseSoftwareComplianceClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.SoftwareComplianceApi),
    call,
  );
}

function cutoverEndpoint<A, E>(
  call: (api: EnterpriseCutoverClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseCutover),
    call,
    options,
  );
}

function listEndpoint<A, E>(
  call: (api: EnterpriseListClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseList),
    call,
  );
}

function windowsEndpoint<A, E>(
  call: (api: EnterpriseWindowsClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(clientEffect(context), (client) => client.EnterpriseWindows),
    call,
  );
}

function migrationEndpoint<A, E>(
  call: (api: FleetMigrationApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(migrationClientEffect(context), (client) => client.FleetMigration),
    call,
    options,
  );
}

type RestrictedSoftwareApiClient = Effect.Success<
  ReturnType<typeof restrictedSoftwareClientEffect>
>["RestrictedSoftwareApi"];

type SecurityApiClient = Effect.Success<ReturnType<typeof securityClientEffect>>["SecurityApi"];
type PatchPolicyApiClient = Effect.Success<ReturnType<typeof patchPolicyClientEffect>>["PatchPolicyApi"];

function patchPolicyEndpoint<A, E>(
  call: (api: PatchPolicyApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(patchPolicyClientEffect(context), (client) => client.PatchPolicyApi),
    call,
    options,
  );
}

function restrictedSoftwareEndpoint<A, E>(
  call: (api: RestrictedSoftwareApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) =>
      Effect.map(restrictedSoftwareClientEffect(context), (client) => client.RestrictedSoftwareApi),
    call,
    options,
  );
}

function securityEndpoint<A, E>(
  call: (api: SecurityApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(securityClientEffect(context), (client) => client.SecurityApi),
    call,
    options,
  );
}

function scriptEndpoint<A, E>(
  call: (api: ScriptApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (context) => Effect.map(scriptClientEffect(context), (client) => client.ScriptApi),
    call,
    options,
  );
}

export type {
  RouteParam,
  EndpointPromise,
  EnterpriseRequestContext,
  EndpointStepUp,
  EnterpriseDownloadOptions,
  EnterpriseApiClient,
  EnterpriseAccountClient,
  EnterpriseAttributeClient,
  EnterpriseDashboardClient,
  EnterpriseIdentityClient,
  EnterpriseUserClient,
  EnterpriseListClient,
  EnterpriseWindowsClient,
  EnterpriseSoftwareUpdateClient,
  EnterpriseOsPolicyClient,
  EnterpriseCutoverClient,
  EnterpriseSoftwareComplianceClient,
  FleetMigrationApiClient,
  SecurityApiClient,
};

export {
  required,
  deviceExportPath,
  endpoint,
  accountEndpoint,
  attributeEndpoint,
  dashboardEndpoint,
  userEndpoint,
  identityEndpoint,
  softwareUpdateEndpoint,
  osPolicyEndpoint,
  softwareComplianceEndpoint,
  cutoverEndpoint,
  listEndpoint,
  windowsEndpoint,
  migrationEndpoint,
  patchPolicyEndpoint,
  restrictedSoftwareEndpoint,
  securityEndpoint,
  scriptEndpoint,
  download,
};
