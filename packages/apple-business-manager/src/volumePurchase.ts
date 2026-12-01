import { openSecret, sealSecret } from "@mattrax/crypto";
import { Effect, Layer, Option, Schema } from "effect";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";
import { parsePlist, PlistValue } from "@mattrax/plist";
import { describeAppleError, parseAppleDate } from "./appleBusinessManager.ts";
import { VppError } from "./errors.js";
import type { VppErrorKind } from "./errors.js";

/**
 * Apple Volume Purchase Program (VPP / Apps and Books) integration.
 *
 * The current v2 API (`https://vpp.itunes.apple.com/mdm`) authenticates every
 * request with the content token (`sToken`) itself as a bearer token. A content
 * token is a base64-encoded JSON object containing `token`, `expDate` and
 * `orgName`; the whole base64 string is the credential.
 *
 * Licence association is asynchronous: Apple returns an event id and later
 * notifications. Mattrax records the local assignment and exposes the event id;
 * it does not claim the device installed the app until the device reports it.
 */

export { VppError };
export type { VppErrorKind };

const fail = (kind: VppErrorKind, message: string, cause?: unknown) =>
  new VppError({ kind, message, cause });

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

type CredentialValue = Schema.Json | PlistValue | undefined;

type CredentialRecord = Record<string, CredentialValue>;

const CredentialValueSchema = Schema.Union([Schema.Json, PlistValue]);

const CredentialRecordSchema = Schema.Record(Schema.String, CredentialValueSchema);

const text = (value: CredentialValue): string | undefined => {
  const string = Option.getOrUndefined(Schema.decodeUnknownOption(Schema.String)(value))?.trim();

  if (string) return string;

  const number = Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Number)(value));

  return number !== undefined && Number.isFinite(number) ? String(number) : undefined;
};

const record = (value: CredentialValue): CredentialRecord | undefined =>
  Schema.is(CredentialRecordSchema)(value) ? value : undefined;

const base64ToBytes = (value: string): Uint8Array => {
  const cleaned = value.replaceAll(/\s/g, "");
  const binary = atob(cleaned);

  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
};

const bytesToBase64 = (bytes: Uint8Array): string => {
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return btoa(binary);
};

const jsonToBase64 = (value: Schema.Json) =>
  bytesToBase64(new TextEncoder().encode(JSON.stringify(value)));

const tryJson = (value: string): Schema.Json | undefined => {
  const trimmed = value.trim();

  if (!trimmed.startsWith("{")) return undefined;

  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(JSON.parse(trimmed)));
  } catch {
    return undefined;
  }
};

export type VppContentToken = {
  /** The original base64 sToken, sent as the bearer token. */
  readonly contentToken: string;
  /** The organizational-unit token embedded inside the sToken. */
  readonly tokenId: string;
  readonly expiresAt: Date;
  readonly orgName: string;
};

/**
 * Parse an uploaded `.vpptoken`/content token. Apple ships the sToken as a
 * base64 string; accepting raw JSON and plist wrappers as well makes renewals
 * less brittle without weakening validation.
 */
export const parseVppTokenUpload = (input: {
  readonly content: string;
  readonly encoding?: "text" | "base64";
}): Effect.Effect<VppContentToken, VppError> =>
  Effect.gen(function* () {
    const raw = input.content.trim();

    if (!raw)
      return yield* Effect.fail(
        fail("invalid_token", "The uploaded Apps and Books token is empty."),
      );

    const candidates: string[] = [];

    if (input.encoding === "base64") {
      try {
        candidates.push(new TextDecoder().decode(base64ToBytes(raw)));
      } catch {
        // Fall through to the raw value; a base64 sToken is handled below.
      }
    }

    candidates.push(raw);

    let decoded: CredentialRecord | undefined;
    let contentToken: string | undefined;
    let fromPlist = false;

    for (const candidate of candidates) {
      const json = tryJson(candidate);
      const value = record(json);

      if (value && json) {
        decoded = value;
        // Raw JSON is not itself the base64 sToken Apple expects. Re-encode it
        // so the stored credential is always a valid bearer value.
        contentToken = jsonToBase64(json);
        break;
      }

      // The normal case: the file content is already the base64 sToken.
      try {
        const value = record(tryJson(new TextDecoder().decode(base64ToBytes(candidate))));

        if (value) {
          decoded = value;
          contentToken = candidate.replaceAll(/\s/g, "");
          break;
        }
      } catch {
        // Not base64 JSON.
      }
    }

    if (!decoded && (raw.startsWith("<?xml") || raw.startsWith("<plist"))) {
      const parsed = yield* parsePlist(raw).pipe(
        Effect.mapError((cause) =>
          fail("invalid_token", "The Apps and Books token plist could not be parsed.", cause),
        ),
      );

      const value = record(parsed);

      if (value) {
        decoded = value;
        fromPlist = true;
      }
    }

    if (!decoded)
      return yield* Effect.fail(
        fail(
          "invalid_token",
          "Unrecognised Apps and Books token. Upload the .vpptoken content token downloaded from Apple Business Manager.",
        ),
      );

    const tokenId = text(decoded.token);
    const orgName = text(decoded.orgName) ?? text(decoded.org_name) ?? text(decoded.orgId);
    const expiresAt = parseAppleDate(decoded.expDate ?? decoded.expiry ?? decoded.expiresAt);

    if (!tokenId)
      return yield* Effect.fail(
        fail("invalid_token", "The Apps and Books token is missing its organizational-unit token."),
      );

    if (!expiresAt)
      return yield* Effect.fail(
        fail("invalid_token", "The Apps and Books token is missing a valid expiry date."),
      );

    if (!orgName)
      return yield* Effect.fail(
        fail("invalid_token", "The Apps and Books token is missing its organization name."),
      );

    if (expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(
        fail(
          "expired",
          "The Apps and Books token has expired. Download a new token from Apple Business Manager.",
        ),
      );

    if (fromPlist)
      contentToken = jsonToBase64({
        token: tokenId,
        expDate: expiresAt.toISOString(),
        orgName,
      });

    if (!contentToken)
      return yield* Effect.fail(
        fail(
          "invalid_token",
          "Unrecognised Apps and Books token. Upload the .vpptoken content token downloaded from Apple Business Manager.",
        ),
      );

    return { contentToken, tokenId, expiresAt, orgName };
  });

export const sealVppToken = async (authSecret: string, token: VppContentToken): Promise<string> =>
  sealSecret(authSecret, JSON.stringify({ ...token, expiresAt: token.expiresAt.toISOString() }));

export const openVppToken = (
  authSecret: string,
  sealed: string,
): Effect.Effect<VppContentToken, VppError> =>
  Effect.gen(function* () {
    const parsed = yield* Effect.tryPromise({
      try: async () => JSON.parse(await openSecret(authSecret, sealed)) as Schema.Json | undefined,
      catch: (cause) =>
        fail(
          "invalid_token",
          "The stored Apps and Books token could not be decrypted. Re-upload the token.",
          cause,
        ),
    });

    const value = record(parsed);
    const contentToken = text(value?.contentToken);
    const tokenId = text(value?.tokenId);
    const orgName = text(value?.orgName);
    const expiresAt = parseAppleDate(value?.expiresAt);

    if (!contentToken || !tokenId || !orgName || !expiresAt)
      return yield* Effect.fail(
        fail("invalid_token", "The stored Apps and Books token is incomplete."),
      );

    return { contentToken, tokenId, orgName, expiresAt };
  });

// ─── VPP v2 client ───────────────────────────────────────────────

export const VPP_BASE_URL = "https://vpp.itunes.apple.com/mdm";

/** Apple answers fast or the token is dead; never hold a sync open. */
export const VPP_REQUEST_TIMEOUT_MS = 15_000;

export type VppAsset = {
  readonly adamId: string;
  readonly name?: string;
  readonly bundleId?: string;
  readonly totalCount: number;
  readonly availableCount: number;
  readonly assignedCount: number;
  readonly retiredCount: number;
  readonly pricingParam?: string;
  readonly deviceAssignable: boolean;
  readonly revocable: boolean;
  readonly productType?: string;
  readonly supportedPlatforms: ReadonlyArray<string>;
};

export type VppAssignment = {
  readonly adamId: string;
  readonly serialNumber?: string;
  readonly clientUserId?: string;
  readonly pricingParam?: string;
};

export type VppClient = {
  readonly listAssets: (contentToken: string) => Effect.Effect<VppAsset[], VppError>;
  readonly listAssignments: (contentToken: string) => Effect.Effect<VppAssignment[], VppError>;
  /**
   * Associate a licence with device serials or user Apple Accounts. Apple
   * accepts exactly one of `serialNumbers` and `clientUserIds` in a request;
   * the service always passes one non-empty list.
   */
  readonly associateAssets: (
    contentToken: string,
    input: {
      readonly adamId: string;
      readonly pricingParam?: string;
      readonly serialNumbers?: ReadonlyArray<string>;
      readonly clientUserIds?: ReadonlyArray<string>;
    },
  ) => Effect.Effect<{ readonly eventId?: string }, VppError>;
  readonly disassociateAssets: (
    contentToken: string,
    input: {
      readonly adamId: string;
      readonly pricingParam?: string;
      readonly serialNumbers?: ReadonlyArray<string>;
      readonly clientUserIds?: ReadonlyArray<string>;
    },
  ) => Effect.Effect<{ readonly eventId?: string }, VppError>;
  readonly revokeAssets: (
    contentToken: string,
    input: { readonly serialNumbers: ReadonlyArray<string> },
  ) => Effect.Effect<{ readonly eventId?: string }, VppError>;
  readonly getEventStatus: (
    contentToken: string,
    eventId: string,
  ) => Effect.Effect<
    {
      readonly eventStatus?: string;
      readonly eventType?: string;
      readonly numCompleted?: number;
      readonly failures?: ReadonlyArray<{
        readonly clientUserId?: string;
        readonly serialNumber?: string;
        readonly errorMessage?: string;
        readonly errorNumber?: number;
      }>;
    },
    VppError
  >;
};

export type VppApiConfig = {
  readonly fetch?: typeof globalThis.fetch;
  readonly timeoutMs?: number;
  readonly baseUrl?: string;
};

const vppErrorKind = (status: number): VppErrorKind => {
  if (status === 401) return "unauthorized";

  if (status === 403) return "forbidden";

  if (status === 404) return "not_found";

  if (status === 409) return "conflict";

  if (status === 429) return "upstream";

  return "upstream";
};

const VppAssetSchema = Schema.Struct({
  adamId: Schema.NonEmptyString,
  name: Schema.optional(Schema.String),
  bundleId: Schema.optional(Schema.String),
  totalCount: Schema.optional(Schema.Number),
  availableCount: Schema.optional(Schema.Number),
  assignedCount: Schema.optional(Schema.Number),
  retiredCount: Schema.optional(Schema.Number),
  pricingParam: Schema.optional(Schema.String),
  deviceAssignable: Schema.optional(Schema.Boolean),
  revocable: Schema.optional(Schema.Boolean),
  productType: Schema.optional(Schema.String),
  supportedPlatforms: Schema.optional(Schema.Array(Schema.String)),
});

const VppAssignmentSchema = Schema.Struct({
  adamId: Schema.NonEmptyString,
  serialNumber: Schema.optional(Schema.String),
  clientUserId: Schema.optional(Schema.String),
  pricingParam: Schema.optional(Schema.String),
});

const VppEventResponseSchema = Schema.Struct({
  eventId: Schema.optional(Schema.NonEmptyString),
});

const VppEventFailureSchema = Schema.Struct({
  clientUserId: Schema.optional(Schema.String),
  serialNumber: Schema.optional(Schema.String),
  errorMessage: Schema.optional(Schema.String),
  errorNumber: Schema.optional(Schema.Number),
});

const VppEventStatusSchema = Schema.Struct({
  eventStatus: Schema.optional(Schema.String),
  eventType: Schema.optional(Schema.String),
  numCompleted: Schema.optional(Schema.Number),
  failures: Schema.optional(Schema.Array(VppEventFailureSchema)),
});

const VppErrorResponseSchema = Schema.Struct({
  errorMessage: Schema.optional(Schema.String),
  errorNumber: Schema.optional(Schema.Number),
});

const VppPageSchema = Schema.Record(Schema.String, Schema.Json);

const VppTotalPagesSchema = Schema.Int;

/** Parse JSON without trusting its shape; callers validate it with a Schema. */
export const parseAppleJson = (text: string): Schema.Json | undefined => {
  try {
    return Schema.decodeUnknownSync(Schema.Json)(JSON.parse(text));
  } catch {
    return undefined;
  }
};

export const makeVppClient = (config: VppApiConfig = {}): VppClient => {
  const doFetch = config.fetch ?? globalThis.fetch;
  const timeoutMs = config.timeoutMs ?? VPP_REQUEST_TIMEOUT_MS;
  const baseUrl = (config.baseUrl ?? VPP_BASE_URL).replace(/\/+$/, "");

  // Every method owns its client, so callers never thread a layer.
  const clientLayer = FetchHttpClient.layer.pipe(
    Layer.provide(Layer.succeed(FetchHttpClient.Fetch, doFetch)),
  );

  /**
   * One Apple Apps and Books request. The deadline covers the response body as
   * well as the headers, so a stalled page fails like a hung connect.
   */
  const request = <T>(
    schema: Schema.Decoder<T>,
    path: string,
    contentToken: string,
    init: { readonly method?: "POST"; readonly body?: string } = {},
  ): Effect.Effect<T | undefined, VppError, HttpClient.HttpClient> =>
    Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;

      const base =
        init.method === "POST"
          ? HttpClientRequest.post(`${baseUrl}${path}`).pipe(
              HttpClientRequest.bodyText(init.body ?? "", "application/json"),
            )
          : HttpClientRequest.get(`${baseUrl}${path}`);

      const sent = yield* Effect.gen(function* () {
        const response = yield* client.execute(
          base.pipe(
            HttpClientRequest.setHeaders({
              accept: "application/json",
              authorization: `Bearer ${contentToken}`,
            }),
          ),
        );

        return {
          status: response.status,
          text: yield* response.text.pipe(Effect.orElseSucceed(() => "")),
        };
      }).pipe(
        Effect.mapError((cause) =>
          fail("upstream", `Apple VPP request failed: ${describeAppleError(cause)}`, cause),
        ),
        Effect.timeoutOrElse({
          duration: timeoutMs,
          orElse: () =>
            Effect.fail(fail("upstream", `Apple VPP request timed out after ${timeoutMs}ms`)),
        }),
      );

      if (sent.status < 200 || sent.status > 299) {
        const body = Option.getOrUndefined(
          Schema.decodeUnknownOption(VppErrorResponseSchema)(parseAppleJson(sent.text)),
        );

        return yield* Effect.fail(
          fail(
            vppErrorKind(sent.status),
            body?.errorMessage
              ? `Apple Apps and Books rejected the request: ${body.errorMessage}`
              : `Apple Apps and Books returned HTTP ${sent.status}.`,
          ),
        );
      }

      if (sent.status === 204) return undefined;

      const json = parseAppleJson(sent.text);

      if (json === undefined)
        return yield* Effect.fail(
          fail("invalid_response", "Apple Apps and Books returned invalid JSON."),
        );

      const decoded = Option.getOrUndefined(Schema.decodeUnknownOption(schema)(json));

      if (decoded === undefined)
        return yield* Effect.fail(
          fail("invalid_response", "Apple Apps and Books returned an invalid response shape."),
        );

      return decoded;
    });

  const paged = <T>(
    path: string,
    contentToken: string,
    key: string,
    valueSchema: Schema.Decoder<T>,
  ): Effect.Effect<T[], VppError, HttpClient.HttpClient> =>
    Effect.gen(function* () {
      const items: T[] = [];
      let pageIndex = 0;

      while (true) {
        if (pageIndex >= 100)
          return yield* Effect.fail(
            fail("invalid_response", "Apple Apps and Books pagination exceeded 100 pages."),
          );

        const page = yield* request(
          VppPageSchema,
          `${path}${path.includes("?") ? "&" : "?"}pageIndex=${pageIndex}`,
          contentToken,
        );

        const values = Option.getOrUndefined(
          Schema.decodeUnknownOption(Schema.Array(valueSchema))(page?.[key]),
        );

        if (!values)
          return yield* Effect.fail(
            fail(
              "invalid_response",
              `Apple Apps and Books page did not include a valid ${key} array.`,
            ),
          );

        const totalPages = Option.getOrUndefined(
          Schema.decodeUnknownOption(VppTotalPagesSchema)(page?.totalPages),
        );

        if (!totalPages || totalPages < 1)
          return yield* Effect.fail(
            fail("invalid_response", "Apple Apps and Books returned an invalid totalPages value."),
          );

        if (totalPages > 100)
          return yield* Effect.fail(
            fail("invalid_response", "Apple Apps and Books pagination exceeded 100 pages."),
          );

        items.push(...values);
        pageIndex++;

        if (pageIndex >= totalPages) break;
      }

      return items;
    });

  const listAssets = (contentToken: string): Effect.Effect<VppAsset[], VppError> =>
    Effect.gen(function* () {
      const assets = yield* paged("/v2/assets", contentToken, "assets", VppAssetSchema);

      return assets.map((asset) => {
        const result: Mutable<VppAsset> = {
          adamId: asset.adamId,
          totalCount: asset.totalCount ?? 0,
          availableCount: asset.availableCount ?? 0,
          assignedCount: asset.assignedCount ?? 0,
          retiredCount: asset.retiredCount ?? 0,
          deviceAssignable: asset.deviceAssignable ?? false,
          revocable: asset.revocable ?? false,
          supportedPlatforms: asset.supportedPlatforms ?? [],
        };

        const name = text(asset.name);
        const bundleId = text(asset.bundleId);
        const pricingParam = text(asset.pricingParam);
        const productType = text(asset.productType);

        if (name) result.name = name;
        if (bundleId) result.bundleId = bundleId;
        if (pricingParam) result.pricingParam = pricingParam;
        if (productType) result.productType = productType;

        return result;
      });
    }).pipe(Effect.provide(clientLayer));

  const listAssignments = (contentToken: string): Effect.Effect<VppAssignment[], VppError> =>
    Effect.gen(function* () {
      const assignments = yield* paged(
        "/v2/assignments",
        contentToken,
        "assignments",
        VppAssignmentSchema,
      );

      return assignments.map((assignment) => {
        const result: Mutable<VppAssignment> = { adamId: assignment.adamId };
        const serialNumber = assignment.serialNumber;
        const clientUserId = assignment.clientUserId;
        const pricingParam = assignment.pricingParam;

        if (serialNumber) result.serialNumber = serialNumber;
        if (clientUserId) result.clientUserId = clientUserId;
        if (pricingParam) result.pricingParam = pricingParam;

        return result;
      });
    }).pipe(Effect.provide(clientLayer));

  /**
   * Apple's associate/disassociate body names the target list explicitly.
   * Sending both lists is rejected by Apple, so only the populated one is
   * included; the service validates that one exists before calling.
   */
  const licenceTarget = (input: {
    readonly serialNumbers?: ReadonlyArray<string>;
    readonly clientUserIds?: ReadonlyArray<string>;
  }) =>
    input.clientUserIds?.length
      ? { clientUserIds: [...input.clientUserIds] }
      : { serialNumbers: [...(input.serialNumbers ?? [])] };

  const associateAssets = (
    contentToken: string,
    input: {
      readonly adamId: string;
      readonly pricingParam?: string;
      readonly serialNumbers?: ReadonlyArray<string>;
      readonly clientUserIds?: ReadonlyArray<string>;
    },
  ): Effect.Effect<{ readonly eventId?: string }, VppError> =>
    Effect.gen(function* () {
      const response = yield* request(
        VppEventResponseSchema,
        "/v2/assets/associate",
        contentToken,
        {
          method: "POST",
          body: JSON.stringify({
            assets: [{ adamId: input.adamId, pricingParam: input.pricingParam }],
            ...licenceTarget(input),
          }),
        },
      );

      return response?.eventId ? { eventId: response.eventId } : {};
    }).pipe(Effect.provide(clientLayer));

  const disassociateAssets = (
    contentToken: string,
    input: {
      readonly adamId: string;
      readonly pricingParam?: string;
      readonly serialNumbers?: ReadonlyArray<string>;
      readonly clientUserIds?: ReadonlyArray<string>;
    },
  ): Effect.Effect<{ readonly eventId?: string }, VppError> =>
    Effect.gen(function* () {
      const response = yield* request(
        VppEventResponseSchema,
        "/v2/assets/disassociate",
        contentToken,
        {
          method: "POST",
          body: JSON.stringify({
            assets: [{ adamId: input.adamId, pricingParam: input.pricingParam }],
            ...licenceTarget(input),
          }),
        },
      );

      return response?.eventId ? { eventId: response.eventId } : {};
    }).pipe(Effect.provide(clientLayer));

  const revokeAssets = (
    contentToken: string,
    input: { readonly serialNumbers: ReadonlyArray<string> },
  ): Effect.Effect<{ readonly eventId?: string }, VppError> =>
    Effect.gen(function* () {
      const response = yield* request(VppEventResponseSchema, "/v2/assets/revoke", contentToken, {
        method: "POST",
        body: JSON.stringify({ serialNumbers: [...input.serialNumbers] }),
      });

      return response?.eventId ? { eventId: response.eventId } : {};
    }).pipe(Effect.provide(clientLayer));

  const getEventStatus = (
    contentToken: string,
    eventId: string,
  ): Effect.Effect<
    {
      readonly eventStatus?: string;
      readonly eventType?: string;
      readonly numCompleted?: number;
      readonly failures?: ReadonlyArray<{
        readonly clientUserId?: string;
        readonly serialNumber?: string;
        readonly errorMessage?: string;
        readonly errorNumber?: number;
      }>;
    },
    VppError
  > =>
    Effect.gen(function* () {
      const response = yield* request(
        VppEventStatusSchema,
        `/v2/status?eventId=${encodeURIComponent(eventId)}`,
        contentToken,
      );

      return {
        eventStatus: response?.eventStatus,
        eventType: response?.eventType,
        numCompleted: response?.numCompleted,
        failures: response?.failures,
      };
    }).pipe(Effect.provide(clientLayer));

  return {
    listAssets,
    listAssignments,
    associateAssets,
    disassociateAssets,
    revokeAssets,
    getEventStatus,
  };
};
