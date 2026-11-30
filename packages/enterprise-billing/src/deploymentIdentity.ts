import { Data, Effect, Layer, Option, Schema } from "effect";
import { and, eq, sql } from "drizzle-orm";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";
import {
  DEPLOYMENT_IDENTITY_HEADERS,
  deploymentIdFromFingerprint,
  deploymentKeyFingerprint,
  deploymentRequestHeaders,
  deploymentRequestTimestampFresh,
  isDeploymentKeyFingerprint,
  isDeploymentPublicKey,
  verifyDeploymentRequest,
} from "@mattrax/crypto";
import { servicesSchema as schema } from "./schema.ts";
import type { ServicesDb } from "./db.ts";

/**
 * Deployment identity registration and signed-request verification.
 *
 * A self-hosted deployment registers its public Ed25519 key with the licence
 * that authenticates it. Thereafter usage and heartbeat calls carry a signature
 * over method, path, timestamp and body. The bearer key remains mandatory in
 * this slice, so older installations that never register a key keep working.
 */

export const DEPLOYMENT_IDENTITY_REGISTER_PATH = "/v1/deployment/identity";
export const DEPLOYMENT_HEARTBEAT_PATH = "/v1/deployment/heartbeat";

/** Upper bound on a registration/heartbeat body; these are tiny JSON objects. */
export const MAX_DEPLOYMENT_IDENTITY_BODY_BYTES = 16 * 1_024;

export const DeploymentIdentityInput = Schema.Struct({
  publicKey: Schema.String,
  fingerprint: Schema.String,
  algorithm: Schema.optional(Schema.String),
});

export type DeploymentIdentityInput = typeof DeploymentIdentityInput.Type;

export const DeploymentIdentityRegistrationRequest = Schema.Struct({
  origin: Schema.String,
  identity: DeploymentIdentityInput,
  /** The key being replaced. It is marked rotated, not revoked. */
  previousFingerprint: Schema.optional(Schema.NullOr(Schema.String)),
});

export type DeploymentIdentityRegistrationRequest =
  typeof DeploymentIdentityRegistrationRequest.Type;

export const DeploymentHeartbeatRequest = Schema.Struct({
  origin: Schema.String,
  identity: Schema.optional(DeploymentIdentityInput),
  version: Schema.optional(Schema.NullOr(Schema.String)),
});

export type DeploymentHeartbeatRequest = typeof DeploymentHeartbeatRequest.Type;

/** Untrusted headers from an Effect HTTP request. */
export type DeploymentRequestHeaders = Readonly<
  Record<string, string | ReadonlyArray<string> | undefined>
>;

export type DeploymentIdentityRow = typeof schema.deploymentIdentity.$inferSelect;

export type DeploymentIdentityRegistrationErrorReason =
  | "invalid_key"
  | "different_license"
  | "revoked"
  | "conflict";

export class DeploymentIdentityRegistrationError extends Data.TaggedError(
  "DeploymentIdentityRegistrationError",
)<{
  readonly reason: DeploymentIdentityRegistrationErrorReason;
  readonly message: string;
}> {}

export class DeploymentIdentityClientError extends Data.TaggedError(
  "DeploymentIdentityClientError",
)<{
  readonly message: string;
  readonly status: number;
}> {}

const invalidKey = (message: string) =>
  new DeploymentIdentityRegistrationError({ reason: "invalid_key", message });

/** Validate public material before it reaches the database. */
export const validateDeploymentIdentity = (
  input: DeploymentIdentityInput,
): Effect.Effect<void, DeploymentIdentityRegistrationError> =>
  Effect.gen(function* () {
    if (!isDeploymentPublicKey(input.publicKey))
      return yield* Effect.fail(invalidKey("The deployment public key is invalid."));

    if (!isDeploymentKeyFingerprint(input.fingerprint))
      return yield* Effect.fail(invalidKey("The deployment key fingerprint is invalid."));

    const expected = yield* Effect.promise(() => deploymentKeyFingerprint(input.publicKey));

    if (expected !== input.fingerprint)
      return yield* Effect.fail(
        invalidKey("The deployment key fingerprint does not match the public key."),
      );

    if (input.algorithm !== undefined && input.algorithm !== "Ed25519")
      return yield* Effect.fail(invalidKey("Only Ed25519 deployment keys are supported."));
  });

/** Public projection returned to a deployment. Never includes private material. */
export const deploymentIdentityProjection = (row: DeploymentIdentityRow) => ({
  fingerprint: row.fingerprint,
  deploymentId: deploymentIdFromFingerprint(row.fingerprint),
  algorithm: row.algorithm,
  createdAt: row.createdAt.toISOString(),
  rotatedAt: row.rotatedAt?.toISOString() ?? null,
  revokedAt: row.revokedAt?.toISOString() ?? null,
  lastSeenAt: row.lastSeenAt?.toISOString() ?? null,
});

export const loadDeploymentIdentity = (db: ServicesDb, fingerprint: string) =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select()
      .from(schema.deploymentIdentity)
      .where(eq(schema.deploymentIdentity.id, fingerprint))
      .limit(1);

    return row;
  });

const loadForLicense = (db: ServicesDb, licenseId: string, fingerprint: string) =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select()
      .from(schema.deploymentIdentity)
      .where(
        and(
          eq(schema.deploymentIdentity.licenseId, licenseId),
          eq(schema.deploymentIdentity.fingerprint, fingerprint),
        ),
      )
      .limit(1);

    return row;
  });

/**
 * Register a public key for a licence. Idempotent for the same fingerprint.
 *
 * A key can belong to only one licence. A revoked key is not silently
 * resurrected: the operator must rotate to a new key.
 */
export const registerDeploymentIdentity = (
  db: ServicesDb,
  input: {
    readonly licenseId: string;
    readonly identity: DeploymentIdentityInput;
    readonly previousFingerprint?: string | null;
    readonly now?: Date;
  },
): Effect.Effect<DeploymentIdentityRow, DeploymentIdentityRegistrationError> =>
  Effect.gen(function* () {
    yield* validateDeploymentIdentity(input.identity);

    const now = input.now ?? new Date();
    const existing = yield* loadForLicense(db, input.licenseId, input.identity.fingerprint);

    if (existing) {
      if (existing.revokedAt)
        return yield* Effect.fail(
          new DeploymentIdentityRegistrationError({
            reason: "revoked",
            message: "This deployment key was revoked. Rotate to a new key.",
          }),
        );

      yield* db
        .update(schema.deploymentIdentity)
        .set({
          publicKey: input.identity.publicKey,
          algorithm: input.identity.algorithm ?? "Ed25519",
          updatedAt: now,
          lastSeenAt: now,
        })
        .where(eq(schema.deploymentIdentity.id, existing.id));

      const refreshed = yield* loadForLicense(db, input.licenseId, input.identity.fingerprint);

      return refreshed ?? existing;
    }

    const otherLicense = yield* loadDeploymentIdentity(db, input.identity.fingerprint);

    if (otherLicense)
      return yield* Effect.fail(
        new DeploymentIdentityRegistrationError({
          reason: "different_license",
          message: "This deployment key is already registered to another licence.",
        }),
      );

    const row: DeploymentIdentityRow = {
      id: input.identity.fingerprint,
      licenseId: input.licenseId,
      publicKey: input.identity.publicKey,
      fingerprint: input.identity.fingerprint,
      algorithm: input.identity.algorithm ?? "Ed25519",
      createdAt: now,
      updatedAt: now,
      rotatedAt: null,
      revokedAt: null,
      lastSeenAt: now,
    };

    yield* db
      .insert(schema.deploymentIdentity)
      .values(row)
      .onConflictDoNothing({ target: schema.deploymentIdentity.id })
      .pipe(
        Effect.mapError(
          () =>
            new DeploymentIdentityRegistrationError({
              reason: "conflict",
              message: "The deployment key registration conflicted. Try again.",
            }),
        ),
      );

    // A concurrent registration may have won the insert. Read the persisted
    // row rather than assuming this call created it.
    const persisted = yield* loadForLicense(db, input.licenseId, input.identity.fingerprint);

    if (!persisted)
      return yield* Effect.fail(
        new DeploymentIdentityRegistrationError({
          reason: "conflict",
          message: "The deployment key registration could not be recorded.",
        }),
      );

    if (persisted.licenseId !== input.licenseId)
      return yield* Effect.fail(
        new DeploymentIdentityRegistrationError({
          reason: "different_license",
          message: "This deployment key is already registered to another licence.",
        }),
      );

    if (input.previousFingerprint && input.previousFingerprint !== persisted.fingerprint) {
      const previous = yield* loadForLicense(db, input.licenseId, input.previousFingerprint);

      if (previous && !previous.revokedAt && !previous.rotatedAt)
        yield* db
          .update(schema.deploymentIdentity)
          .set({ rotatedAt: now, updatedAt: now })
          .where(eq(schema.deploymentIdentity.id, previous.id));
    }

    return persisted;
  }).pipe(
    Effect.mapError((error) =>
      error instanceof DeploymentIdentityRegistrationError
        ? error
        : new DeploymentIdentityRegistrationError({
            reason: "conflict",
            message: "The deployment key registration could not be recorded.",
          }),
    ),
  );

/** Mark one key unusable. Other keys for the same licence stay valid. */
export const revokeDeploymentIdentity = (
  db: ServicesDb,
  input: { readonly licenseId: string; readonly fingerprint: string; readonly now?: Date },
): Effect.Effect<DeploymentIdentityRow | undefined> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();

    yield* db
      .update(schema.deploymentIdentity)
      .set({ revokedAt: now, updatedAt: now })
      .where(
        and(
          eq(schema.deploymentIdentity.licenseId, input.licenseId),
          eq(schema.deploymentIdentity.fingerprint, input.fingerprint),
        ),
      );

    return yield* loadForLicense(db, input.licenseId, input.fingerprint);
  }).pipe(Effect.orDie);

/** Record that a registered key was used. */
export const touchDeploymentIdentity = (
  db: ServicesDb,
  input: { readonly licenseId: string; readonly fingerprint: string; readonly now?: Date },
) =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();

    yield* db
      .update(schema.deploymentIdentity)
      .set({ lastSeenAt: now, updatedAt: now })
      .where(
        and(
          eq(schema.deploymentIdentity.licenseId, input.licenseId),
          eq(schema.deploymentIdentity.fingerprint, input.fingerprint),
        ),
      );
  });

const headerValue = (headers: DeploymentRequestHeaders, name: string): string | undefined => {
  const match = Object.entries(headers).find(([key]) => key.toLowerCase() === name);
  const value = match?.[1];

  if (typeof value === "string") return value.trim() || undefined;

  return value?.[0]?.trim() || undefined;
};

export type DeploymentRequestSignatureHeaders = {
  readonly fingerprint: string;
  readonly timestamp: string;
  readonly signature: string;
};

/** True when the caller attempted a signature, even if it is incomplete. */
export const hasDeploymentSignatureHeaders = (headers: DeploymentRequestHeaders): boolean =>
  Boolean(
    headerValue(headers, DEPLOYMENT_IDENTITY_HEADERS.fingerprint) ??
    headerValue(headers, DEPLOYMENT_IDENTITY_HEADERS.timestamp) ??
    headerValue(headers, DEPLOYMENT_IDENTITY_HEADERS.signature),
  );

/** Read signature headers. All three must be present to count as signed. */
export const readDeploymentRequestSignature = (
  headers: DeploymentRequestHeaders,
): DeploymentRequestSignatureHeaders | undefined => {
  const fingerprint = headerValue(headers, DEPLOYMENT_IDENTITY_HEADERS.fingerprint);
  const timestamp = headerValue(headers, DEPLOYMENT_IDENTITY_HEADERS.timestamp);
  const signature = headerValue(headers, DEPLOYMENT_IDENTITY_HEADERS.signature);

  if (!fingerprint || !timestamp || !signature) return undefined;

  return { fingerprint, timestamp, signature };
};

export type DeploymentRequestVerification =
  | { readonly kind: "unsigned" }
  | { readonly kind: "verified"; readonly fingerprint: string }
  | { readonly kind: "invalid"; readonly reason: string };

/**
 * Verify a signature when one is present.
 *
 * `unsigned` is the legacy bearer-only path. An `invalid` result must fail the
 * request: a caller that attempted a signature must not be silently downgraded
 * to bearer authentication.
 */
export const verifyDeploymentRequestSignature = (
  db: ServicesDb,
  input: {
    readonly licenseId: string;
    readonly method: string;
    readonly path: string;
    readonly body: string;
    readonly headers: DeploymentRequestHeaders;
    readonly now?: number;
  },
): Effect.Effect<DeploymentRequestVerification> =>
  Effect.gen(function* () {
    const signature = readDeploymentRequestSignature(input.headers);

    if (!signature)
      return hasDeploymentSignatureHeaders(input.headers)
        ? ({ kind: "invalid", reason: "incomplete" } as const)
        : ({ kind: "unsigned" } as const);

    if (!isDeploymentKeyFingerprint(signature.fingerprint))
      return { kind: "invalid", reason: "fingerprint" } as const;

    if (!deploymentRequestTimestampFresh(signature.timestamp, input.now ?? Date.now()))
      return { kind: "invalid", reason: "timestamp" } as const;

    const row = yield* loadForLicense(db, input.licenseId, signature.fingerprint);

    if (!row) return { kind: "invalid", reason: "unknown_key" } as const;
    if (row.revokedAt) return { kind: "invalid", reason: "revoked" } as const;

    const verified = yield* Effect.promise(() =>
      verifyDeploymentRequest(
        row.publicKey,
        {
          method: input.method,
          path: input.path,
          timestamp: signature.timestamp,
          body: input.body,
        },
        signature.signature,
      ),
    );

    if (!verified) return { kind: "invalid", reason: "signature" } as const;

    yield* touchDeploymentIdentity(db, {
      licenseId: input.licenseId,
      fingerprint: row.fingerprint,
      ...(input.now === undefined ? {} : { now: new Date(input.now) }),
    });

    return { kind: "verified", fingerprint: row.fingerprint } as const;
  }).pipe(Effect.orDie);

/** The signer shape the billing transport consumes. */
export type DeploymentRequestSigner = {
  readonly fingerprint: string;
  readonly publicKey: string;
  readonly algorithm?: string;
  readonly signRequest: (input: {
    readonly method: string;
    readonly path: string;
    readonly body: string;
    readonly timestamp?: string;
  }) => Effect.Effect<
    { readonly timestamp: string; readonly signature: string },
    { readonly message: string }
  >;
};

export type DeploymentIdentityClient = {
  readonly register: (input: {
    readonly origin: string;
    readonly identity: DeploymentIdentityInput;
    readonly previousFingerprint?: string | null;
  }) => Effect.Effect<
    {
      readonly status: "ok";
      readonly fingerprint: string;
      readonly deploymentId: string;
    },
    DeploymentIdentityClientError
  >;
  readonly heartbeat: (input: {
    readonly origin: string;
    readonly identity?: DeploymentIdentityInput;
    readonly version?: string | null;
    readonly signer?: DeploymentRequestSigner;
  }) => Effect.Effect<
    {
      readonly status: "ok";
      readonly deploymentId: string | null;
      readonly signed: boolean;
    },
    DeploymentIdentityClientError
  >;
};

export type DeploymentIdentityClientOptions = {
  /** Services origin, e.g. `https://services.mattrax.app`. */
  readonly url: string;
  /** Deployment licence key; sent only in the Authorization header. */
  readonly licenseKey: string;
  readonly fetch?: typeof globalThis.fetch;
  readonly httpClient?: HttpClient.HttpClient;
};

const RegisterReply = Schema.Struct({
  status: Schema.Literal("ok"),
  fingerprint: Schema.String,
  deploymentId: Schema.String,
});

const HeartbeatReply = Schema.Struct({
  status: Schema.Literal("ok"),
  deploymentId: Schema.NullOr(Schema.String),
  signed: Schema.Boolean,
});

const ErrorBody = Schema.Struct({ message: Schema.optional(Schema.String) });

const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

const clientFailure = (message: string, status: number) =>
  new DeploymentIdentityClientError({ message, status });

const endpoint = (base: string, path: string) => {
  const url = new URL(path, base.endsWith("/") ? base : `${base}/`);

  if (url.protocol !== "https:") throw new Error("MATTRAX_SERVICES_URL must be an https: URL");

  return url.toString();
};

const safeJson = (text: string): Schema.Json | undefined => {
  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(JSON.parse(text)));
  } catch {
    return undefined;
  }
};

export const makeDeploymentIdentityClient = ({
  url,
  licenseKey,
  fetch,
  httpClient,
}: DeploymentIdentityClientOptions): DeploymentIdentityClient => {
  const post = <A>(
    path: string,
    body: Readonly<Record<string, Schema.Json>>,
    codec: Schema.Decoder<A>,
    signer?: DeploymentRequestSigner,
  ): Effect.Effect<A, DeploymentIdentityClientError> =>
    Effect.gen(function* () {
      const target = yield* Effect.try({
        try: () => endpoint(url, path),
        catch: (cause) =>
          clientFailure(cause instanceof Error ? cause.message : "Invalid services URL", 500),
      });

      const client =
        httpClient ?? Option.getOrUndefined(yield* Effect.serviceOption(HttpClient.HttpClient));

      if (!client)
        return yield* Effect.fail(
          clientFailure("The deployment identity HTTP client is not configured.", 500),
        );

      const text = JSON.stringify(body);
      const signed = signer
        ? Option.getOrUndefined(
            yield* Effect.option(signer.signRequest({ method: "POST", path, body: text })),
          )
        : undefined;

      let request = HttpClientRequest.post(target).pipe(
        HttpClientRequest.bearerToken(licenseKey),
        HttpClientRequest.acceptJson,
        HttpClientRequest.bodyText(text, "application/json"),
      );

      if (signed && signer)
        request = HttpClientRequest.setHeaders(
          request,
          deploymentRequestHeaders(signer.fingerprint, signed.timestamp, signed.signature),
        );

      const exchange = Effect.gen(function* () {
        const response = yield* client.execute(request);

        return { status: response.status, text: yield* response.text };
      }).pipe(
        Effect.mapError(() =>
          clientFailure("The services deployment is unavailable. Try again shortly.", 502),
        ),
        Effect.timeoutOrElse({
          duration: 15_000,
          orElse: () =>
            Effect.fail(
              clientFailure("The services deployment did not answer within 15000ms.", 504),
            ),
        }),
      );

      const { status, text: responseText } = yield* exchange;

      if (status < 200 || status > 299) {
        const parsed = Option.getOrUndefined(
          Schema.decodeUnknownOption(ErrorBody)(safeJson(responseText)),
        );

        return yield* Effect.fail(
          clientFailure(
            parsed?.message ?? "The services deployment rejected the deployment identity request.",
            status,
          ),
        );
      }

      const decoded = Option.getOrUndefined(
        Schema.decodeUnknownOption(codec)(safeJson(responseText)),
      );

      if (!decoded)
        return yield* Effect.fail(
          clientFailure("The services deployment returned an invalid response.", 502),
        );

      return decoded;
    });

  const run = <A>(effect: Effect.Effect<A, DeploymentIdentityClientError>) =>
    fetch ? Effect.provide(effect, fetchClientLayer(fetch)) : effect;

  return {
    register: (input) =>
      run(
        post(
          DEPLOYMENT_IDENTITY_REGISTER_PATH,
          {
            origin: input.origin,
            identity: {
              publicKey: input.identity.publicKey,
              fingerprint: input.identity.fingerprint,
              ...(input.identity.algorithm ? { algorithm: input.identity.algorithm } : {}),
            },
            ...(input.previousFingerprint
              ? { previousFingerprint: input.previousFingerprint }
              : {}),
          },
          RegisterReply,
        ),
      ),
    heartbeat: (input) =>
      run(
        post(
          DEPLOYMENT_HEARTBEAT_PATH,
          {
            origin: input.origin,
            ...(input.identity
              ? {
                  identity: {
                    publicKey: input.identity.publicKey,
                    fingerprint: input.identity.fingerprint,
                    ...(input.identity.algorithm ? { algorithm: input.identity.algorithm } : {}),
                  },
                }
              : {}),
            ...(input.version ? { version: input.version } : {}),
          },
          HeartbeatReply,
          input.signer,
        ),
      ),
  };
};

/** Update the licence's heartbeat and return the registration projection. */
export const recordDeploymentHeartbeat = (
  db: ServicesDb,
  input: { readonly licenseId: string; readonly now?: Date },
) =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();

    yield* db
      .update(schema.deploymentLicense)
      .set({ lastSeenAt: now, updatedAt: now })
      .where(eq(schema.deploymentLicense.id, input.licenseId));
  });

export { deploymentIdFromFingerprint };

/** Count active keys, used by the ops CLI to warn about an unfinished rotation. */
export const countActiveDeploymentIdentities = (db: ServicesDb, licenseId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ id: schema.deploymentIdentity.id })
      .from(schema.deploymentIdentity)
      .where(
        and(
          eq(schema.deploymentIdentity.licenseId, licenseId),
          sql`${schema.deploymentIdentity.revokedAt} IS NULL`,
        ),
      );

    return rows.length;
  });
