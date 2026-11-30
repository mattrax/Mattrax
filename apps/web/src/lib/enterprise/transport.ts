import { AccountId, ApprovalId, AttributeId, ConnectionId, DashboardId, FleetMigrationId, GroupId, InvitationId, MigrationEntryId, PolicyId, ReportId, RoleId, SessionId, TagId, TenantId, UserId, ViewId, WebhookDeliveryId, WebhookId, WidgetId } from "@mattrax/crypto";
import { Effect, Option, Schema } from "effect";
import { HttpBody, HttpClient, HttpClientRequest, HttpClientResponse, HttpMethod } from "effect/http";
import { HttpApiClient } from "effect/http-api";
import { approvalFailure, errorTag, raisedFailure, stepUpFailure } from "~/lib/errors";
import { ApprovalRequiredError, approvalHeaders, registerApprovalRetry } from "~/lib/approval-retry";
import type { ApprovalRetryInput } from "~/lib/approval-retry";
import { webHttpClientLayer } from "~/lib/web-http";
import { enterpriseSecurityHeaders } from "~/lib/enterprise-headers";
import { resolveTenantId } from "~/lib/tenant";
import type { TenantRoutingDirectory } from "~/lib/tenant";
import { requestStepUp, stepUpGrant, StepUpActionSchema, StepUpMethodSchema } from "~/lib/step-up-bus";
import type { StepUpAction } from "~/lib/step-up-bus";
import { getRequestEvent, isServer } from "@solidjs/web";
import { ApprovalRequired, EnterpriseBadRequest, StepUpRequired, fleetMigrationHttpApi, makeEnterpriseClient, restrictedSoftwareHttpApi, scriptHttpApi } from "@mattrax/enterprise-domain/client";
import type { DeviceSearchQuery } from "@mattrax/enterprise-domain/client";

type RouteParam = string | undefined;

type EndpointPromise<A, E> = Promise<A> & { readonly __error?: E };

type EnterpriseApiClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseApi"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseApplication"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseSoftwareCatalogue"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseGroup"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseDeviceView"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseDeviceHandover"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseWindows"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseOnboarding"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseApproval"] &
  Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseScopeTag"];

type EnterpriseAccountClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseAccount"];

type EnterpriseAdminClient = Effect.Success<ReturnType<typeof clientEffect>>["EnterpriseAdmin"];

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

type ScriptApiClient = Effect.Success<ReturnType<typeof scriptClientEffect>>["ScriptApi"];

/**
 * Migration cohorts are their own HttpApi, like scripts, so the main contract's
 * generated client type stays within TypeScript's declaration-size limit.
 */
const migrationClientEffect = (
  headers: Readonly<Record<string, string>>,
  context: EnterpriseRequestContext = {},
) => {
  const event = requestEventOf(context);
  const origin = enterpriseRequestOrigin(context);
  const baseUrl = event
    ? new URL("/", event.request.url).toString()
    : (globalThis.location?.origin ?? "/");

  return HttpApiClient.make(fleetMigrationHttpApi, {
    baseUrl,
    transformClient: (client) =>
      HttpClient.mapRequest((request) =>
        HttpClientRequest.setHeaders(request, {
          ...headers,
          ...enterpriseSecurityHeaders(request.method, origin),
        }),
      )(client),
  });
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
  approvalId: ApprovalId,
  viewId: ViewId,
  widgetId: WidgetId,
  entryId: MigrationEntryId,
  deliveryId: WebhookDeliveryId,
  invitationId: InvitationId,
  tagId: TagId,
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

const clientEffect = (
  headers: Readonly<Record<string, string>>,
  context: EnterpriseRequestContext = {},
) => {
  const event = requestEventOf(context);
  const origin = enterpriseRequestOrigin(context);
  const baseUrl = event
    ? new URL("/", event.request.url).toString()
    : (globalThis.location?.origin ?? "/");

  return makeEnterpriseClient({
    baseUrl,
    transformClient: (client) =>
      HttpClient.mapRequest((request) =>
        HttpClientRequest.setHeaders(request, {
          ...headers,
          ...enterpriseSecurityHeaders(request.method, origin),
        }),
      )(client),
  });
};

/**
 * Scripts are their own HttpApi so the main contract's generated client type
 * stays within TypeScript's declaration-size limit.
 */
const scriptClientEffect = (
  headers: Readonly<Record<string, string>>,
  context: EnterpriseRequestContext = {},
) => {
  const event = requestEventOf(context);
  const origin = enterpriseRequestOrigin(context);
  const baseUrl = event
    ? new URL("/", event.request.url).toString()
    : (globalThis.location?.origin ?? "/");

  return HttpApiClient.make(scriptHttpApi, {
    baseUrl,
    transformClient: (client) =>
      HttpClient.mapRequest((request) =>
        HttpClientRequest.setHeaders(request, {
          ...headers,
          ...enterpriseSecurityHeaders(request.method, origin),
        }),
      )(client),
  });
};

/** Restricted software is its own contract for the same declaration-size reason. */
const restrictedSoftwareClientEffect = (
  headers: Readonly<Record<string, string>>,
  context: EnterpriseRequestContext = {},
) => {
  const event = requestEventOf(context);
  const origin = enterpriseRequestOrigin(context);
  const baseUrl = event
    ? new URL("/", event.request.url).toString()
    : (globalThis.location?.origin ?? "/");

  return HttpApiClient.make(restrictedSoftwareHttpApi, {
    baseUrl,
    transformClient: (client) =>
      HttpClient.mapRequest((request) =>
        HttpClientRequest.setHeaders(request, {
          ...headers,
          ...enterpriseSecurityHeaders(request.method, origin),
        }),
      )(client),
  });
};

/**
 * Per-call request seams. Production callers omit both; tests provide a fake
 * transport and, for SSR header assertions, a request event. Unlike a module
 * mock this stays local to one call, so the shared module graph is unaffected.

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

const decodeAction = Schema.decodeUnknownOption(StepUpActionSchema);
const decodeMethods = Schema.decodeUnknownOption(Schema.Array(StepUpMethodSchema));


const runEndpoint = <A>(
  attempt: (grant?: string, approval?: ApprovalRetryInput) => Promise<A>,
  options: EndpointStepUp = { stepUp: false },
): Promise<A> => {
  const action = options.stepUp || undefined;

  const run = async (approval?: ApprovalRetryInput): Promise<A> => {
    try {
      return await attempt(stepUpGrant(action), approval);
    } catch (error) {
      const failure = raisedFailure(error);

      if (errorTag(failure) === "ApprovalRequired") {
        const fields = approvalFailure(failure);
        const requestId = fields.requestId;

        if (requestId) {
          const status = fields.status === "approved" ? "approved" : "pending";

          registerApprovalRetry({
            requestId,
            action: options.approvalAction ?? action ?? "approval",
            retry: async (input) => {
              await run(input);
            },
          });

          throw new ApprovalRequiredError({
            message:
              status === "approved"
                ? "This request is approved. Retry with this approval."
                : "This action needs approval from another administrator.",
            requestId,
            status,
          });
        }

        throw error;
      }

      if (errorTag(failure) !== "StepUpRequired") throw error;

      const fields = stepUpFailure(failure);
      const required = Option.getOrUndefined(decodeAction(fields.action)) ?? action;

      if (!required) throw error;

      const methods = Option.getOrUndefined(decodeMethods(fields.methods));
      const grant = await requestStepUp(required, methods);

      return await attempt(grant, approval);
    }
  };

  return run();
};

function endpointWith<Client, A, E>(
  makeClient: (
    headers: Readonly<Record<string, string>>,
    context: EnterpriseRequestContext,
  ) => Effect.Effect<Client, never, HttpClient.HttpClient>,
  call: (api: Client) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  const attempt = (grant?: string, approval?: ApprovalRetryInput) => {
    const effect = makeClient(enterpriseRequestHeaders(grant, approval, options), options).pipe(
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

    // SAFETY: the assertion restores the generic success type the client erases.
    return Effect.runPromise(
      effect.pipe(Effect.provide(options.transport ?? webHttpClientLayer)),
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
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => ({
        ...client.EnterpriseApi,
        ...client.EnterpriseApplication,
        ...client.EnterpriseSoftwareCatalogue,
        ...client.EnterpriseGroup,
        ...client.EnterpriseDeviceView,
        ...client.EnterpriseDeviceHandover,
        ...client.EnterpriseWindows,
        ...client.EnterpriseOnboarding,
        ...client.EnterpriseApproval,
        ...client.EnterpriseScopeTag,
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
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseAccount),
    call,
    options,
  );
}

function adminEndpoint<A, E>(
  call: (api: EnterpriseAdminClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseAdmin),
    call,
  );
}

function attributeEndpoint<A, E>(
  call: (api: EnterpriseAttributeClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseAttribute),
    call,
    options,
  );
}

function dashboardEndpoint<A, E>(
  call: (api: EnterpriseDashboardClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseDashboard),
    call,
  );
}

function userEndpoint<A, E>(
  call: (api: EnterpriseUserClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseUser),
    call,
    options,
  );
}

function identityEndpoint<A, E>(
  call: (api: EnterpriseIdentityClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseIdentity),
    call,
    options,
  );
}

function softwareUpdateEndpoint<A, E>(
  call: (api: EnterpriseSoftwareUpdateClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseSoftwareUpdate),
    call,
  );
}

function osPolicyEndpoint<A, E>(
  call: (api: EnterpriseOsPolicyClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseOsPolicy),
    call,
    options,
  );
}

function cutoverEndpoint<A, E>(
  call: (api: EnterpriseCutoverClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseCutover),
    call,
    options,
  );
}

function listEndpoint<A, E>(
  call: (api: EnterpriseListClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseList),
    call,
  );
}

function windowsEndpoint<A, E>(
  call: (api: EnterpriseWindowsClient) => Effect.Effect<A, E, never>,
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(clientEffect(headers, context), (client) => client.EnterpriseWindows),
    call,
  );
}

function migrationEndpoint<A, E>(
  call: (api: FleetMigrationApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(migrationClientEffect(headers, context), (client) => client.FleetMigration),
    call,
    options,
  );
}

type RestrictedSoftwareApiClient = Effect.Success<
  ReturnType<typeof restrictedSoftwareClientEffect>
>["RestrictedSoftwareApi"];

function restrictedSoftwareEndpoint<A, E>(
  call: (api: RestrictedSoftwareApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(
        restrictedSoftwareClientEffect(headers, context),
        (client) => client.RestrictedSoftwareApi,
      ),
    call,
    options,
  );
}

function scriptEndpoint<A, E>(
  call: (api: ScriptApiClient) => Effect.Effect<A, E, never>,
  options: EndpointStepUp = { stepUp: false },
): EndpointPromise<A, E | EnterpriseBadRequest> {
  return endpointWith(
    (headers, context) =>
      Effect.map(scriptClientEffect(headers, context), (client) => client.ScriptApi),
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
  EnterpriseAdminClient,
  EnterpriseAttributeClient,
  EnterpriseDashboardClient,
  EnterpriseIdentityClient,
  EnterpriseUserClient,
  EnterpriseListClient,
  EnterpriseWindowsClient,
  EnterpriseSoftwareUpdateClient,
  EnterpriseOsPolicyClient,
  EnterpriseCutoverClient,
  FleetMigrationApiClient,
};

export {
  required,
  deviceExportPath,
  endpoint,
  accountEndpoint,
  adminEndpoint,
  attributeEndpoint,
  dashboardEndpoint,
  userEndpoint,
  identityEndpoint,
  softwareUpdateEndpoint,
  osPolicyEndpoint,
  cutoverEndpoint,
  listEndpoint,
  windowsEndpoint,
  migrationEndpoint,
  restrictedSoftwareEndpoint,
  scriptEndpoint,
  download,
};
