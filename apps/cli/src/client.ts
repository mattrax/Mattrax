import { Cause, Effect, Option, Schema, Stream } from "effect";
import {
  Headers,
  HttpClient,
  HttpClientError,
  HttpClientRequest,
  HttpClientResponse,
} from "effect/http";
import type {
  CreateGroupRequest as CreateGroupRequestSchema,
  CreatePolicyRequest as CreatePolicyRequestSchema,
  DeviceActionRequest as DeviceActionRequestSchema,
  DeviceSearchQuery as DeviceSearchQuerySchema,
  SaveGroupRequest as SaveGroupRequestSchema,
  PatchPolicyRequest as PatchPolicyRequestSchema,
} from "@mattrax/enterprise-domain/client";
import {
  DeviceActionResponse as DeviceActionResponseSchema,
  DeviceHealthResponse as DeviceHealthResponseSchema,
  DeviceListResponse as DeviceListResponseSchema,
  DeviceRow as DeviceRowSchema,
  DeviceSearchResponse as DeviceSearchResponseSchema,
  GroupListResponse as GroupListResponseSchema,
  GroupNode as GroupNodeSchema,
  IdResponse as IdResponseSchema,
  MeResponse as MeResponseSchema,
  PolicyListResponse as PolicyListResponseSchema,
  PolicyRow as PolicyRowSchema,
  TenantEnrollmentInfo as TenantEnrollmentInfoSchema,
  TenantListResponse as TenantListResponseSchema,
} from "@mattrax/enterprise-domain/client";
import { CliFailure } from "./failure.ts";
import { redactSecrets } from "./redact.ts";

type TenantList = typeof TenantListResponseSchema.Type;

type DeviceList = typeof DeviceListResponseSchema.Type;

type DeviceRow = typeof DeviceRowSchema.Type;

type DeviceSearchQuery = typeof DeviceSearchQuerySchema.Type;

type DeviceSearch = typeof DeviceSearchResponseSchema.Type;

type DeviceHealth = typeof DeviceHealthResponseSchema.Type;

type DeviceAction = typeof DeviceActionResponseSchema.Type;

type DeviceActionRequest = typeof DeviceActionRequestSchema.Type;

type GroupList = typeof GroupListResponseSchema.Type;

type GroupNode = typeof GroupNodeSchema.Type;

type GroupPayload = typeof CreateGroupRequestSchema.Type;

type SaveGroupPayload = typeof SaveGroupRequestSchema.Type;

type PolicyList = typeof PolicyListResponseSchema.Type;

type PolicyRow = typeof PolicyRowSchema.Type;

type PolicyPayload = typeof CreatePolicyRequestSchema.Type;

type PatchPolicyPayload = typeof PatchPolicyRequestSchema.Type;

type IdResponse = typeof IdResponseSchema.Type;

type Me = typeof MeResponseSchema.Type;

type Enrollment = typeof TenantEnrollmentInfoSchema.Type;

const StatusOk = Schema.Struct({ status: Schema.Literal("ok") });

/**
 * The Enterprise API returns its tagged envelope (`_tag`/`message`), while
 * OAuth endpoints return the RFC 6749 envelope (`error`/`error_description`).
 * Decode both so an OAuth failure keeps its reason instead of becoming a
 * generic "Request failed".
 */
const ApiErrorBody = Schema.Struct({
  _tag: Schema.optional(Schema.String),
  message: Schema.optional(Schema.String),
  error: Schema.optional(Schema.String),
  error_description: Schema.optional(Schema.String),
});

type HttpMethod = "GET" | "POST" | "PATCH" | "PUT" | "DELETE";

interface ApiRequest {
  readonly method: HttpMethod;
  readonly path: string;
  readonly query?: Readonly<Record<string, string | number | undefined>>;
  /** Already serialized JSON, so the transport never needs an untyped body. */
  readonly body?: string;
}

/** The subset of the API the CLI uses. Tests provide a fake implementation. */
export interface MattraxApi {
  readonly me: () => Effect.Effect<Me, CliFailure>;
  readonly listTenants: () => Effect.Effect<TenantList, CliFailure>;
  readonly searchDevices: (
    tenantId: string,
    query: DeviceSearchQuery,
  ) => Effect.Effect<DeviceSearch, CliFailure>;
  readonly listDevices: (tenantId: string) => Effect.Effect<DeviceList, CliFailure>;
  readonly getDevice: (tenantId: string, deviceId: string) => Effect.Effect<DeviceRow, CliFailure>;
  readonly getDeviceHealth: (
    tenantId: string,
    deviceId: string,
  ) => Effect.Effect<DeviceHealth, CliFailure>;
  readonly deviceAction: (
    tenantId: string,
    deviceId: string,
    payload: DeviceActionRequest,
  ) => Effect.Effect<DeviceAction, CliFailure>;
  readonly deviceUnenroll: (tenantId: string, deviceId: string) => Effect.Effect<void, CliFailure>;
  readonly listGroups: (tenantId: string) => Effect.Effect<GroupList, CliFailure>;
  readonly getGroup: (tenantId: string, groupId: string) => Effect.Effect<GroupNode, CliFailure>;
  readonly createGroup: (
    tenantId: string,
    payload: GroupPayload,
  ) => Effect.Effect<IdResponse, CliFailure>;
  readonly saveGroup: (
    tenantId: string,
    groupId: string,
    payload: SaveGroupPayload,
  ) => Effect.Effect<void, CliFailure>;
  readonly listPolicies: (tenantId: string) => Effect.Effect<PolicyList, CliFailure>;
  readonly getPolicy: (tenantId: string, policyId: string) => Effect.Effect<PolicyRow, CliFailure>;
  readonly createPolicy: (
    tenantId: string,
    payload: PolicyPayload,
  ) => Effect.Effect<IdResponse, CliFailure>;
  readonly patchPolicy: (
    tenantId: string,
    policyId: string,
    payload: PatchPolicyPayload,
  ) => Effect.Effect<void, CliFailure>;
  readonly getEnrollment: (tenantId: string) => Effect.Effect<Enrollment, CliFailure>;
}

const apiUrl = (origin: string, path: string): string => `${origin}/api/v1${path}`;

const responseText = (
  response: HttpClientResponse.HttpClientResponse,
): Effect.Effect<string, HttpClientError.HttpClientError> => {
  const web = HttpClientResponse.toWeb(response);

  if (Option.isSome(web) && web.value.body === null) return Effect.succeed("");

  return response.stream.pipe(
    Stream.runCollect,
    Effect.map((chunks) => {
      const arrays = Array.from(chunks);
      const length = arrays.reduce((total, chunk) => total + chunk.byteLength, 0);
      const bytes = new Uint8Array(length);
      let offset = 0;

      for (const chunk of arrays) {
        bytes.set(chunk, offset);
        offset += chunk.byteLength;
      }

      return new TextDecoder().decode(bytes);
    }),
  );
};

const decodeErrorBody = (body: string): Option.Option<typeof ApiErrorBody.Type> => {
  try {
    return Schema.decodeUnknownOption(ApiErrorBody)(JSON.parse(body));
  } catch {
    return Option.none();
  }
};

const NON_JSON_DETAIL = "The server returned a non-JSON error response.";

const firstNonEmpty = (...values: ReadonlyArray<string | undefined>): string | undefined => {
  for (const value of values) {
    const trimmed = value?.trim();

    if (trimmed) return trimmed;
  }

  return undefined;
};

const errorFromResponse = (status: number, body: string, requestId: string | null): CliFailure => {
  const parsed = decodeErrorBody(body);

  // A reverse proxy, load balancer or framework default page can contain SQL,
  // credentials or personal data. Never render its body: only trusted JSON
  // envelopes contribute a message, and anything else gets a fixed summary.
  const value = Option.getOrUndefined(parsed);

  // `error` is the OAuth tag, never repeated as the description. Empty or
  // whitespace-only fields fall through to the next source.
  const tag = firstNonEmpty(value?._tag, value?.error);
  const detail = redactSecrets(
    firstNonEmpty(value?.message, value?.error_description) ??
      (value ? "Request failed" : NON_JSON_DETAIL),
  ).slice(0, 500);
  const correlation = requestId ? ` [request ${redactSecrets(requestId)}]` : "";

  return new CliFailure({
    message: `API request failed with HTTP ${status}${tag ? ` (${tag})` : ""}: ${detail}${correlation}`,
  });
};

/**
 * A small HttpClient-based client for the versioned Enterprise API. Every response
 * is decoded with the shared `@mattrax/enterprise-domain` schema so a server
 * change fails loudly instead of producing partial output.
 */
export const createHttpApi = (
  client: HttpClient.HttpClient,
  origin: string,
  token: string,
): MattraxApi => {
  const call = <A>(
    schema: Schema.ConstraintDecoder<A, never>,
    request: ApiRequest,
  ): Effect.Effect<A, CliFailure> =>
    Effect.gen(function* () {
      const requestForMethod = {
        GET: HttpClientRequest.get,
        POST: HttpClientRequest.post,
        PATCH: HttpClientRequest.patch,
        PUT: HttpClientRequest.put,
        DELETE: HttpClientRequest.delete,
      }[request.method];
      let httpRequest = requestForMethod(apiUrl(origin, request.path)).pipe(
        HttpClientRequest.setHeaders({
          authorization: `Bearer ${token}`,
          accept: "application/json",
        }),
      );

      if (request.query) {
        const query = Object.fromEntries(
          Object.entries(request.query).filter(
            (entry): entry is [string, string | number] => entry[1] !== undefined,
          ),
        );

        httpRequest = HttpClientRequest.setUrlParams(httpRequest, query);
      }

      if (request.body)
        httpRequest = HttpClientRequest.bodyText(httpRequest, request.body, "application/json");

      const { response, text } = yield* client.execute(httpRequest).pipe(
        Effect.mapError(
          (cause) =>
            new CliFailure({
              message: `Could not reach ${origin}: ${
                cause instanceof Error ? cause.message : "network error"
              }`,
            }),
        ),
        Effect.flatMap((response) =>
          responseText(response).pipe(
            Effect.mapError(
              () => new CliFailure({ message: `Could not read the response from ${origin}.` }),
            ),
            Effect.map((text) => ({ response, text })),
          ),
        ),
        Effect.timeout(30_000),
        Effect.mapError((cause) =>
          Cause.isTimeoutError(cause)
            ? new CliFailure({ message: `Request to ${origin} timed out after 30 seconds.` })
            : cause,
        ),
      );

      if (response.status < 200 || response.status >= 300)
        return yield* Effect.fail(
          errorFromResponse(
            response.status,
            text,
            Option.getOrUndefined(Headers.get(response.headers, "x-request-id")) ?? null,
          ),
        );

      const parsed = yield* Effect.try({
        try: () => JSON.parse(text),
        catch: () =>
          new CliFailure({
            message: `${request.method} ${request.path} returned invalid JSON.`,
            hint: "Check whether a reverse proxy in front of the API rewrites responses.",
          }),
      });

      return yield* Schema.decodeUnknownEffect(schema)(parsed).pipe(
        Effect.mapError(
          (error) =>
            new CliFailure({
              message: `${request.method} ${request.path} returned an unexpected response: ${error.message}`,
            }),
        ),
      );
    });

  const sendVoid = (
    method: HttpMethod,
    path: string,
    body?: string,
  ): Effect.Effect<void, CliFailure> => call(StatusOk, { method, path, body }).pipe(Effect.asVoid);

  /** Page size requested from the legacy complete-list endpoints. */
  const LIST_PAGE_SIZE = 500;

  /** Rows a CLI command may load before it asks the operator to narrow the scope. */
  const LIST_MAX_ROWS = 10_000;

  /**
   * Read a legacy collection completely.
   *
   * The tenant collection endpoints serve a bounded page, so a command that
   * diffs or prints the whole set walks the pages itself. The cap keeps a
   * runaway tenant from exhausting memory; beyond it the command fails and
   * names the limit rather than silently reporting a partial set.
   */
  const listAll = <A>(
    load: (offset: number) => Effect.Effect<{ rows: ReadonlyArray<A>; total: number }, CliFailure>,
  ): Effect.Effect<{ rows: ReadonlyArray<A>; total: number }, CliFailure> =>
    Effect.gen(function* () {
      const rows: A[] = [];
      let total = 0;
      let offset = 0;

      while (offset < LIST_MAX_ROWS) {
        const page = yield* load(offset);

        total = page.total;
        rows.push(...page.rows);

        if (page.rows.length === 0 || rows.length >= total) break;

        offset += page.rows.length;
      }

      if (rows.length < total)
        return yield* Effect.fail(
          new CliFailure({
            message: `This tenant has ${total} rows, more than the ${LIST_MAX_ROWS} a command reads. Narrow the command to a smaller scope.`,
          }),
        );

      return { rows, total };
    });

  return {
    me: () => call(MeResponseSchema, { method: "GET", path: "/me" }),
    listTenants: () => call(TenantListResponseSchema, { method: "GET", path: "/tenants" }),
    searchDevices: (tenantId, query) =>
      call(DeviceSearchResponseSchema, {
        method: "GET",
        path: `/tenants/${encodeURIComponent(tenantId)}/devices/search`,
        query: {
          q: query.q,
          status: query.status,
          proto: query.proto,
          groupId: query.groupId,
          health: query.health,
          limit: query.limit,
          offset: query.offset,
          sort: query.sort,
          direction: query.direction,
        },
      }),
    listDevices: (tenantId) =>
      listAll((offset) =>
        call(DeviceListResponseSchema, {
          method: "GET",
          path: `/tenants/${encodeURIComponent(tenantId)}/devices`,
          query: { limit: LIST_PAGE_SIZE, offset },
        }),
      ),
    getDevice: (tenantId, deviceId) =>
      call(DeviceRowSchema, {
        method: "GET",
        path: `/tenants/${encodeURIComponent(tenantId)}/devices/${encodeURIComponent(deviceId)}`,
      }),
    getDeviceHealth: (tenantId, deviceId) =>
      call(DeviceHealthResponseSchema, {
        method: "GET",
        path: `/tenants/${encodeURIComponent(tenantId)}/devices/${encodeURIComponent(deviceId)}/health`,
      }),
    deviceAction: (tenantId, deviceId, payload) =>
      call(DeviceActionResponseSchema, {
        method: "POST",
        path: `/tenants/${encodeURIComponent(tenantId)}/devices/${encodeURIComponent(deviceId)}/action`,
        body: JSON.stringify(payload),
      }),
    deviceUnenroll: (tenantId, deviceId) =>
      sendVoid(
        "POST",
        `/tenants/${encodeURIComponent(tenantId)}/devices/${encodeURIComponent(deviceId)}/unenroll`,
      ),
    listGroups: (tenantId) =>
      listAll((offset) =>
        call(GroupListResponseSchema, {
          method: "GET",
          path: `/tenants/${encodeURIComponent(tenantId)}/groups`,
          query: { limit: LIST_PAGE_SIZE, offset },
        }),
      ),
    getGroup: (tenantId, groupId) =>
      call(GroupNodeSchema, {
        method: "GET",
        path: `/tenants/${encodeURIComponent(tenantId)}/groups/${encodeURIComponent(groupId)}`,
      }),
    createGroup: (tenantId, payload) =>
      call(IdResponseSchema, {
        method: "POST",
        path: `/tenants/${encodeURIComponent(tenantId)}/groups`,
        body: JSON.stringify(payload),
      }),
    saveGroup: (tenantId, groupId, payload) =>
      sendVoid(
        "PATCH",
        `/tenants/${encodeURIComponent(tenantId)}/groups/${encodeURIComponent(groupId)}`,
        JSON.stringify(payload),
      ),
    listPolicies: (tenantId) =>
      listAll((offset) =>
        call(PolicyListResponseSchema, {
          method: "GET",
          path: `/tenants/${encodeURIComponent(tenantId)}/policies`,
          query: { limit: LIST_PAGE_SIZE, offset },
        }),
      ),
    getPolicy: (tenantId, policyId) =>
      call(PolicyRowSchema, {
        method: "GET",
        path: `/tenants/${encodeURIComponent(tenantId)}/policies/${encodeURIComponent(policyId)}`,
      }),
    createPolicy: (tenantId, payload) =>
      call(IdResponseSchema, {
        method: "POST",
        path: `/tenants/${encodeURIComponent(tenantId)}/policies`,
        body: JSON.stringify(payload),
      }),
    patchPolicy: (tenantId, policyId, payload) =>
      sendVoid(
        "PATCH",
        `/tenants/${encodeURIComponent(tenantId)}/policies/${encodeURIComponent(policyId)}`,
        JSON.stringify(payload),
      ),
    getEnrollment: (tenantId) =>
      call(TenantEnrollmentInfoSchema, {
        method: "GET",
        path: `/tenants/${encodeURIComponent(tenantId)}/enrollment`,
      }),
  };
};
