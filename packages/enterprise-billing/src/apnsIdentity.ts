import { Data, Effect, identity, Layer, Option, Schema } from "effect";
import { and, eq, sql } from "drizzle-orm";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";
import { ApnsIdentityState, ApnsIdentityStatus } from "@mattrax/enterprise-domain";
import { servicesSchema as schema } from "./schema.ts";
import type { ServicesDb } from "./db.ts";

/**
 * Client for the services deployment's vendor APNs identity API.
 *
 * The application generates the RSA key pair and CSR locally and keeps the
 * private key. Only the public CSR crosses the wire; the response is the Apple
 * plist the operator uploads to Apple's Push Certificates Portal.
 */

export class ApnsIdentityError extends Data.TaggedError("ApnsIdentityError")<{
  readonly message: string;
  readonly status: number;
  readonly state?: ApnsIdentityState;
}> {}

const APNS_IDENTITY_TIMEOUT_MS = 15_000;

const StatusBody = ApnsIdentityStatus;

const CsrBody = Schema.Struct({
  requestId: Schema.String,
  plist: Schema.String,
  certificateSigningRequest: Schema.String,
  signature: Schema.String,
  certificateChain: Schema.String,
  issuedAt: Schema.String,
});

const ErrorBody = Schema.Struct({
  message: Schema.optional(Schema.String),
  state: Schema.optional(ApnsIdentityState),
});

export type ApnsIdentityCsr = typeof CsrBody.Type;

export type ApnsIdentityClient = {
  readonly status: (input: {
    readonly origin: string;
  }) => Effect.Effect<ApnsIdentityStatus, ApnsIdentityError>;
  readonly requestCsr: (input: {
    readonly origin: string;
    /** Base64 encoded DER CSR. The private key never leaves the deployment. */
    readonly csrDer: string;
    readonly organization: string;
    readonly organizationalUnit: string;
  }) => Effect.Effect<ApnsIdentityCsr, ApnsIdentityError>;
};

export type ApnsIdentityOptions = {
  /** Services origin, e.g. `https://services.mattrax.app`. */
  readonly url: string;
  /** Deployment licence key; sent only in the Authorization header. */
  readonly licenseKey: string;
  /** Injected fetch seam for tests; production uses the shared HttpClient. */
  readonly fetch?: typeof globalThis.fetch;
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
};

const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

const endpoint = (base: string, path: string) => {
  const url = new URL(path, base.endsWith("/") ? base : `${base}/`);

  if (url.protocol !== "https:") throw new Error("MATTRAX_SERVICES_URL must be an https: URL");

  return url.toString();
};

const failure = (message: string, status: number, state?: ApnsIdentityState) =>
  new ApnsIdentityError({ message, status, ...(state ? { state } : {}) });

export const makeApnsIdentityClient = ({
  url,
  licenseKey,
  fetch,
  httpClient,
}: ApnsIdentityOptions): ApnsIdentityClient => {
  const post = <A>(
    path: string,
    body: Readonly<Record<string, Schema.Json>>,
    codec: Schema.Decoder<A>,
  ): Effect.Effect<A, ApnsIdentityError> =>
    Effect.gen(function* () {
      const target = yield* Effect.try({
        try: () => endpoint(url, path),
        catch: (cause) =>
          failure(cause instanceof Error ? cause.message : "Invalid services URL", 500),
      });

      const client =
        httpClient ?? Option.getOrUndefined(yield* Effect.serviceOption(HttpClient.HttpClient));

      if (!client)
        return yield* Effect.fail(failure("The APNs identity HTTP client is not configured.", 500));

      const exchange = Effect.gen(function* () {
        const response = yield* client.execute(
          HttpClientRequest.post(target).pipe(
            HttpClientRequest.bearerToken(licenseKey),
            HttpClientRequest.acceptJson,
            HttpClientRequest.bodyText(JSON.stringify(body), "application/json"),
          ),
        );

        return { status: response.status, text: yield* response.text };
      }).pipe(
        Effect.mapError(() =>
          failure("The APNs identity service is unavailable. Try again shortly.", 502),
        ),
        Effect.timeoutOrElse({
          duration: APNS_IDENTITY_TIMEOUT_MS,
          orElse: () =>
            Effect.fail(
              failure(
                `The APNs identity service did not answer within ${APNS_IDENTITY_TIMEOUT_MS}ms.`,
                504,
              ),
            ),
        }),
      );

      const { status, text } = yield* exchange;

      if (status < 200 || status > 299) {
        const parsed = Option.getOrUndefined(Schema.decodeUnknownOption(ErrorBody)(safeJson(text)));

        return yield* Effect.fail(
          failure(
            parsed?.message ?? "The APNs identity service rejected the request.",
            status,
            parsed?.state,
          ),
        );
      }

      const decoded = Option.getOrUndefined(Schema.decodeUnknownOption(codec)(safeJson(text)));

      if (!decoded)
        return yield* Effect.fail(
          failure("The APNs identity service returned an invalid response.", 502),
        );

      return decoded;
    });

  const run = <A>(effect: Effect.Effect<A, ApnsIdentityError>) =>
    fetch ? Effect.provide(effect, fetchClientLayer(fetch)) : identity(effect);

  return {
    status: (input) => run(post("/v1/apns/identity/status", { origin: input.origin }, StatusBody)),
    requestCsr: (input) =>
      run(
        post(
          "/v1/apns/identity/csr",
          {
            origin: input.origin,
            csr: input.csrDer,
            organization: input.organization,
            organizationalUnit: input.organizationalUnit,
          },
          CsrBody,
        ),
      ),
  };
};

const safeJson = (text: string): Schema.Json | undefined => {
  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(JSON.parse(text)));
  } catch {
    return undefined;
  }
};

/**
 * Storage helpers shared by the services Worker and its tests.
 *
 * They live beside the schema so the Worker never imports a second physical
 * copy of drizzle just to type a query.
 */

export type ApnsIdentityApprovalRow = typeof schema.apnsIdentityApproval.$inferSelect;
export type ApnsIdentityRequestRow = typeof schema.apnsIdentityRequest.$inferSelect;

export const loadApnsIdentityApproval = (db: ServicesDb, licenseId: string) =>
  Effect.gen(function* () {
    const [approval] = yield* db
      .select()
      .from(schema.apnsIdentityApproval)
      .where(eq(schema.apnsIdentityApproval.licenseId, licenseId))
      .limit(1);

    return approval;
  });

export const loadApnsIdentityRequest = (db: ServicesDb, licenseId: string, csrSha256: string) =>
  Effect.gen(function* () {
    const [request] = yield* db
      .select()
      .from(schema.apnsIdentityRequest)
      .where(
        and(
          eq(schema.apnsIdentityRequest.licenseId, licenseId),
          eq(schema.apnsIdentityRequest.csrSha256, csrSha256),
        ),
      )
      .limit(1);

    return request;
  });

/**
 * Insert or refresh a signature row. A retry for an unchanged CSR is handled
 * before this call; a rotated vendor certificate replaces the stored plist so
 * the next download is not stale.
 */
export const saveApnsIdentityRequest = (db: ServicesDb, request: ApnsIdentityRequestRow) =>
  db
    .insert(schema.apnsIdentityRequest)
    .values(request)
    .onConflictDoUpdate({
      target: [schema.apnsIdentityRequest.licenseId, schema.apnsIdentityRequest.csrSha256],
      set: {
        organization: request.organization,
        organizationalUnit: request.organizationalUnit,
        plist: request.plist,
        certificateSigningRequest: request.certificateSigningRequest,
        signature: request.signature,
        certificateChain: request.certificateChain,
        vendorCertificateSha256: request.vendorCertificateSha256,
        vendorCertificateNotAfter: request.vendorCertificateNotAfter,
        updatedAt: request.updatedAt,
      },
    })
    .pipe(Effect.asVoid);

/**
 * Charge one signing request against a fixed window kept in D1, so the quota is
 * shared by every Worker isolate. Returns false once the window is full.
 */
export const consumeApnsIdentityRateLimit = (
  db: ServicesDb,
  licenseId: string,
  limit: number,
  windowSeconds: number,
  now: Date,
) =>
  Effect.gen(function* () {
    const windowMs = windowSeconds * 1_000;
    const windowStart = new Date(Math.floor(now.getTime() / windowMs) * windowMs);
    const key = `apns-csr:${licenseId}`;

    const [charged] = yield* db
      .insert(schema.apnsIdentityRateLimit)
      .values({ key, windowStart, count: 1, updatedAt: now })
      .onConflictDoUpdate({
        target: schema.apnsIdentityRateLimit.key,
        set: {
          count: sql`CASE WHEN ${schema.apnsIdentityRateLimit.windowStart} = ${windowStart.getTime()} THEN ${schema.apnsIdentityRateLimit.count} + 1 ELSE 1 END`,
          windowStart,
          updatedAt: now,
        },
      })
      .returning({ count: schema.apnsIdentityRateLimit.count });

    return (charged?.count ?? limit + 1) <= limit;
  });
