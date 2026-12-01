import { ByodEnrollmentId } from "@mattrax/crypto";
import { Data, Effect, Layer, Schedule, Stream } from "effect";
import {
  FetchHttpClient,
  HttpClient,
  HttpClientError,
  HttpClientRequest,
  HttpRouter,
  HttpServerResponse,
} from "effect/http";
import { and, eq, gt, isNull } from "drizzle-orm";
import { Db, schema } from "@mattrax/enterprise-core";
import {
  EnterpriseService,
  enterpriseErrorStatus,
  isWebhookUrlAllowed,
} from "@mattrax/enterprise-domain";
import { appleByodTokenProblem } from "./appleByodDocument.js";
import { createAppleByodRateLimiter } from "./appleByodRateLimit.js";

/**
 * Account-driven Apple User Enrollment (BYOD) endpoints.
 *
 * Apple's client flow (iOS 15/iPadOS 15 and later) is:
 *
 * 1. GET /.well-known/com.apple.remotemanagement?user-identifier=...&model-family=...
 *    -> {"Servers":[{"Version":"mdm-byod","BaseURL":"..."}]}
 * 2. POST the signed enrollment request to BaseURL.
 *    -> 401 with WWW-Authenticate: Bearer method="apple-as-web", url="..."
 * 3. The web-auth URL is opened in ASWebAuthenticationSession; the tenant's IdP
 *    signs the user in (the callback is the existing Entra SSO callback).
 * 4. The callback returns 308 to
 *    apple-remotemanagement-user-login://authentication-results?access-token=...
 * 5. POST the same signed request to BaseURL with Authorization: Bearer ...
 *    -> 200 and the signed BYOD enrollment profile.
 *
 * The access token is single-use, short-lived and bound to the tenant, the
 * authenticated Mattrax account, the Managed Apple Account and a SHA-256 of the
 * device request body. Redemption is one conditional UPDATE, so a replayed
 * callback URL or token cannot install a second profile.
 */

const MAX_ENROLLMENT_BODY_BYTES = 64 * 1024;

const CHALLENGE_TTL_MILLIS = 10 * 60 * 1000;
const byodRateLimiter = createAppleByodRateLimiter();

const hex = (bytes: Uint8Array) =>
  Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

const sha256Hex = async (value: Uint8Array | string) => {
  const bytes = typeof value === "string" ? new TextEncoder().encode(value) : value;
  const buffer = new ArrayBuffer(bytes.byteLength);

  new Uint8Array(buffer).set(bytes);

  const digest = await crypto.subtle.digest("SHA-256", buffer);

  return hex(new Uint8Array(digest));
};

const json = (body: unknown, status: number) =>
  HttpServerResponse.jsonUnsafe(body as never, {
    status,
    headers: {
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
    },
  });

const text = (body: string, status: number) =>
  HttpServerResponse.text(body, {
    status,
    headers: {
      "cache-control": "no-store",
      "content-type": "text/plain; charset=utf-8",
      "x-content-type-options": "nosniff",
    },
  });

const errorTagOf = (error: unknown): string | undefined => {
  if (typeof error !== "object" || error === null || !("_tag" in error)) return undefined;

  return typeof error._tag === "string" ? error._tag : undefined;
};

const errorMessageOf = (error: unknown): string | undefined => {
  if (typeof error !== "object" || error === null || !("message" in error)) return undefined;

  return typeof error.message === "string" ? error.message : undefined;
};

/**
 * Provider and signing failures are typed by the service. Answer with the
 * matching status and its authored copy instead of collapsing every case into
 * a generic 503. The cause is logged above; the response never includes it.
 */
const byodFailureReference = () => "byod-" + crypto.randomUUID().replaceAll("-", "").slice(0, 12);

const byodProfileFailure = (error: unknown, reference: string) => {
  const message = errorMessageOf(error)?.replaceAll(/\s+/g, " ").trim().slice(0, 300);
  const tag = errorTagOf(error);

  switch (tag) {
    case "EnterpriseNotFound":
      return text(message || "Unknown tenant.", enterpriseErrorStatus(tag));
    case "EnterpriseNotConfigured":
      return text(
        message || "Account-driven enrollment is not fully configured for this organisation.",
        enterpriseErrorStatus(tag),
      );
    case "EnterpriseForbidden":
      return text(
        message || "Account-driven enrollment is not allowed for this organisation.",
        enterpriseErrorStatus(tag),
      );
    case "EnterpriseBadRequest":
      return text(
        message || "The BYOD enrollment profile could not be prepared. Start the enrollment again.",
        enterpriseErrorStatus(tag),
      );
    case "EnterpriseConflict":
      return text(
        message ||
          "The BYOD enrollment conflicts with the current state. Start the enrollment again.",
        enterpriseErrorStatus(tag),
      );
    default:
      return text(
        "The BYOD enrollment service is temporarily unavailable. (Reference: " + reference + ")",
        503,
      );
  }
};

/** The public origin, which differs from the loopback URL in a self-host. */
const publicOrigin = (request: {
  readonly url: string;
  readonly headers: Record<string, string | undefined>;
}) => {
  const url = new URL(request.url, "http://localhost");
  const configured = request.headers["x-mattrax-public-origin"]?.trim();
  const host =
    request.headers["x-mattrax-public-host"]?.trim() || request.headers.host?.trim() || url.host;

  if (configured) {
    try {
      const parsed = new URL(configured);

      if (parsed.protocol === "https:" || parsed.hostname === "localhost") return parsed.origin;
    } catch {
      // Fall through to the request origin.
    }
  }

  const protocol =
    url.protocol === "http:" && !/^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(host)
      ? "https:"
      : url.protocol;

  return protocol + "//" + host;
};

export const appleByodPublicHost = (request: {
  readonly url: string;
  readonly headers: Record<string, string | undefined>;
}) => {
  const configured = request.headers["x-mattrax-public-host"]?.trim();

  if (configured) return configured.toLowerCase();

  const header = request.headers.host?.trim();

  if (header) return header.toLowerCase();

  return new URL(request.url, "http://localhost").host.toLowerCase();
};

const bearerToken = (header: string | undefined) => {
  if (!header) return undefined;
  const match = /^Bearer\s+(.+)$/i.exec(header.trim());
  const token = match?.[1]?.trim();

  return token && token.length >= 20 && token.length <= 512 ? token : undefined;
};

const disposition = (filename: string) =>
  'attachment; filename="' + filename.replaceAll('"', "") + '"';

export type BoundedBodyResult =
  | { readonly ok: true; readonly body: Uint8Array }
  | { readonly ok: false; readonly reason: "too_large" | "read_error" };

/**
 * Read a request body without buffering an unbounded upload. The stream is
 * abandoned as soon as it crosses the limit, so a hostile client cannot make
 * the Worker allocate megabytes before the size check. A stream that fails
 * before the cap is reported as `read_error`, not as an oversized body.
 */
export const readBoundedBody = (
  request: {
    readonly stream: Stream.Stream<Uint8Array, unknown>;
  },
  limit: number,
): Effect.Effect<BoundedBodyResult, never> =>
  Effect.gen(function* () {
    const chunks: Uint8Array[] = [];
    const tooLarge = Symbol("too_large");
    let total = 0;
    const result = yield* Stream.runForEach(request.stream, (chunk) => {
      total += chunk.byteLength;

      if (total > limit) return Effect.fail(tooLarge);

      chunks.push(chunk);

      return Effect.void;
    }).pipe(
      Effect.match({
        onFailure: (error): "too_large" | "read_error" =>
          error === tooLarge ? "too_large" : "read_error",
        onSuccess: () => "ok" as const,
      }),
    );

    if (result !== "ok") return { ok: false as const, reason: result };

    const body = new Uint8Array(total);
    let offset = 0;

    for (const chunk of chunks) {
      body.set(chunk, offset);
      offset += chunk.byteLength;
    }

    return { ok: true as const, body };
  });

/** Apple follows at most three same-domain hops during discovery. */
export const APPLE_BYOD_DISCOVERY_MAX_HOPS = 3;

/** Upper bound for one discovery request, so a hanging endpoint fails with a timeout. */
export const APPLE_BYOD_DISCOVERY_TIMEOUT_MS = 5_000;

/**
 * Cap on the discovery body read from the selected domain. The document is a
 * few hundred bytes; the cap stops a tenant-controlled endpoint from making the
 * shared runtime buffer and decode an arbitrarily large response.
 */
export const APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES = 64 * 1024;

export const APPLE_BYOD_DISCOVERY_RETRY_ATTEMPTS = 2;

const APPLE_BYOD_DISCOVERY_RETRY_BASE_DELAY_MS = 100;

/** A discovery hop that never produced a usable response. */
export class AppleByodDiscoveryError extends Data.TaggedError("AppleByodDiscoveryError")<{
  readonly reason: "unreachable" | "timeout" | "body";
  readonly message: string;
  readonly cause: unknown;
}> {}

export type AppleByodDiscoveryHop = {
  readonly status: number;
  readonly location: string | undefined;
  readonly contentType: string | undefined;
  readonly text: string;
};

/**
 * Fetch one discovery hop with a deadline and a bounded retry for transport
 * failures. Redirects are left to the caller so every hop can be validated
 * against the selected domain before it is followed.
 */
export const fetchAppleByodDiscoveryHop = (
  url: URL,
  options: { readonly timeoutMs?: number; readonly retryAttempts?: number } = {},
): Effect.Effect<AppleByodDiscoveryHop, AppleByodDiscoveryError> => {
  const timeoutMs = options.timeoutMs ?? APPLE_BYOD_DISCOVERY_TIMEOUT_MS;

  const request = HttpClientRequest.get(url).pipe(
    HttpClientRequest.setHeader("accept", "application/json"),
  );

  return Effect.gen(function* () {
    const response = yield* HttpClient.execute(request).pipe(
      Effect.mapError(
        (cause) =>
          new AppleByodDiscoveryError({
            reason: "unreachable",
            message: "Could not reach https://" + url.host + "/.",
            cause,
          }),
      ),
    );

    // Read through the body cap instead of `response.text`: the endpoint is
    // tenant-selected, so the stream is abandoned as soon as it crosses the
    // limit and no unbounded string is ever materialised. A body-less response
    // (204/205/304 or a manual redirect) has no stream to read, which is the
    // same empty body `response.text` used to return.
    const body = response.stream.pipe(
      Stream.catchIf(
        (error) =>
          HttpClientError.isHttpClientError(error) && error.reason._tag === "EmptyBodyError",
        () => Stream.empty,
      ),
    );
    const bounded = yield* readBoundedBody({ stream: body }, APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES);

    if (!bounded.ok)
      return yield* Effect.fail(
        new AppleByodDiscoveryError({
          reason: "body",
          message:
            bounded.reason === "too_large"
              ? `The discovery response exceeded ${APPLE_BYOD_DISCOVERY_MAX_BODY_BYTES} bytes.`
              : "The discovery response body could not be read.",
          cause: new Error(bounded.reason),
        }),
      );

    return {
      status: response.status,
      location: response.headers["location"],
      contentType: response.headers["content-type"],
      text: new TextDecoder().decode(bounded.body),
    };
  }).pipe(
    Effect.provide(FetchHttpClient.layer),
    // Manual redirects keep every hop on the same-origin allowlist.
    Effect.provideService(FetchHttpClient.RequestInit, { redirect: "manual" }),
    Effect.retry({
      schedule: Schedule.exponential(APPLE_BYOD_DISCOVERY_RETRY_BASE_DELAY_MS),
      times: options.retryAttempts ?? APPLE_BYOD_DISCOVERY_RETRY_ATTEMPTS,
      // An oversized or unreadable body is deterministic for this hop; retrying
      // it only multiplies the allocation the cap is meant to bound.
      while: (error) => error.reason !== "body",
    }),
    Effect.timeoutOrElse({
      duration: timeoutMs,
      orElse: () =>
        Effect.fail(
          new AppleByodDiscoveryError({
            reason: "timeout",
            message: `https://${url.host}/ did not answer within ${timeoutMs}ms.`,
            cause: new Error("discovery timed out"),
          }),
        ),
    }),
  );
};

export type AppleByodDiscoveryReport = {
  readonly ok: boolean;
  readonly status: string | undefined;
  readonly contentType: string | undefined;
  readonly body: string | undefined;
  readonly errors: ReadonlyArray<string>;
};

/**
 * Fetch the discovery document over the public origin, following only
 * same-domain redirects. Workers cannot inspect DNS, so the selected domain is
 * the SSRF bound; the same limitation is documented for webhooks.
 *
 * Transport failures are folded into the report's errors so the admin test
 * shows a cause-specific message, while the hop API keeps its typed failure.
 */
export const probeAppleByodDiscovery = (input: {
  readonly organizationId: string;
  readonly domain: string;
  readonly timeoutMs?: number;
  readonly retryAttempts?: number;
}): Effect.Effect<AppleByodDiscoveryReport> =>
  Effect.gen(function* () {
    const allowedHosts = new Set([input.domain]);
    const failures: string[] = [];
    let current = new URL(
      "https://" +
        input.domain +
        "/.well-known/com.apple.remotemanagement?user-identifier=" +
        encodeURIComponent("byod-check@" + input.domain) +
        "&model-family=iPhone",
    );

    if (!isWebhookUrlAllowed(current.toString())) {
      return {
        ok: false as const,
        status: undefined,
        contentType: undefined,
        body: undefined,
        errors: ["The selected domain is not a public HTTPS hostname."],
      };
    }

    let response: AppleByodDiscoveryHop | undefined;

    for (let hop = 0; hop < APPLE_BYOD_DISCOVERY_MAX_HOPS; hop++) {
      const fetched = yield* fetchAppleByodDiscoveryHop(current, {
        ...(input.timeoutMs === undefined ? {} : { timeoutMs: input.timeoutMs }),
        ...(input.retryAttempts === undefined ? {} : { retryAttempts: input.retryAttempts }),
      }).pipe(
        Effect.catchTag("AppleByodDiscoveryError", (error) =>
          Effect.logWarning("Apple BYOD discovery hop failed", error).pipe(
            Effect.map(() => {
              failures.push(error.message);

              return undefined;
            }),
          ),
        ),
      );

      // Keep the last response so a later failed hop still reports its
      // status/content-type/body in the diagnostic result.
      if (!fetched) break;

      response = fetched;

      if (response.status < 300 || response.status >= 400) break;

      const location = response.location;

      if (!location) {
        failures.push("The discovery endpoint redirected without a Location header.");

        break;
      }

      const next = new URL(location, current);

      if (!allowedHosts.has(next.hostname.toLowerCase()) || !isWebhookUrlAllowed(next.toString())) {
        failures.push("The discovery endpoint redirected outside the selected domain.");

        break;
      }

      current = next;
    }

    if (!response) {
      return {
        ok: false as const,
        status: undefined,
        contentType: undefined,
        body: undefined,
        errors: failures.length > 0 ? failures : ["The discovery endpoint did not respond."],
      };
    }

    const contentType = response.contentType;
    const text = response.text;
    const body = text.length > 2_000 ? text.slice(0, 2_000) + "..." : text;

    if (response.status !== 200) {
      failures.push("The discovery endpoint answered HTTP " + response.status + ".");
    }

    if (!contentType?.toLowerCase().includes("application/json")) {
      failures.push("The discovery endpoint did not answer with application/json.");
    }

    let decoded: unknown;

    try {
      decoded = JSON.parse(text);
    } catch {
      decoded = undefined;
      failures.push("The discovery response is not valid JSON.");
    }

    const servers =
      decoded && typeof decoded === "object" && "Servers" in decoded
        ? (decoded as { Servers?: unknown }).Servers
        : undefined;
    const first = Array.isArray(servers) && servers.length === 1 ? servers[0] : undefined;
    const version =
      first && typeof first === "object" && "Version" in first
        ? (first as { Version?: unknown }).Version
        : undefined;
    const baseUrl =
      first && typeof first === "object" && "BaseURL" in first
        ? (first as { BaseURL?: unknown }).BaseURL
        : undefined;

    if (version !== "mdm-byod") {
      failures.push('The document must contain exactly one server with Version "mdm-byod".');
    }

    if (typeof baseUrl !== "string") {
      failures.push("The document is missing a string BaseURL.");
    } else {
      try {
        const parsed = new URL(baseUrl);

        if (parsed.protocol !== "https:") failures.push("BaseURL must use https.");

        if (!allowedHosts.has(parsed.hostname.toLowerCase()))
          failures.push("BaseURL points at a host outside this tenant.");

        if (parsed.pathname !== "/mdm/apple/byod/" + input.organizationId + "/enroll")
          failures.push("BaseURL does not point at this tenant's BYOD enrollment endpoint.");
      } catch {
        failures.push("BaseURL is not a valid absolute URL.");
      }
    }

    return {
      ok: failures.length === 0,
      status: String(response.status),
      contentType,
      body,
      errors: failures,
    };
  });

/** Build the discovery response so its content type and cache policy are testable. */
export const appleByodDiscoveryResponse = (result: { status: number; body: unknown }) =>
  HttpServerResponse.jsonUnsafe(result.body as never, {
    status: result.status,
    headers: {
      "cache-control": "no-store",
      "content-type": "application/json; charset=utf-8",
      "x-content-type-options": "nosniff",
    },
  });

export const appleByodRoutes = Layer.mergeAll(
  HttpRouter.add("GET", "/.well-known/com.apple.remotemanagement", (request) =>
    Effect.gen(function* () {
      const service = yield* EnterpriseService;
      const result = yield* service.appleByodDiscovery(appleByodPublicHost(request));

      return appleByodDiscoveryResponse(result);
    }).pipe(
      Effect.catchCause((cause) =>
        Effect.logError("Apple BYOD discovery failed", cause).pipe(
          Effect.as(
            json({ error: "The Apple device management service is temporarily unavailable." }, 503),
          ),
        ),
      ),
    ),
  ),
  HttpRouter.add("POST", "/mdm/apple/byod/:organizationId/enroll", (request) =>
    Effect.gen(function* () {
      const service = yield* EnterpriseService;
      const db = yield* Db;
      const url = new URL(request.url, "http://localhost");
      const organizationId = url.pathname.split("/")[4] ?? "";

      if (!organizationId) return text("Unknown tenant.", 404);

      if (!byodRateLimiter.allow(request.headers))
        return text("Too many enrollment attempts. Wait a minute and try again.", 429);

      const bounded = yield* readBoundedBody(request, MAX_ENROLLMENT_BODY_BYTES);

      if (!bounded.ok) return text("The enrollment request is too large.", 413);

      const body = bounded.body;

      if (body.byteLength === 0) return text("An enrollment request body is required.", 400);

      const host = appleByodPublicHost(request);
      const config = yield* db.query.appleByodConfig.findFirst({
        where: { organizationId },
      });

      if (!config || !config.enabled)
        return text("Account-driven enrollment is not enabled for this organisation.", 403);

      if (config.domain && config.domain !== host)
        return text("The discovery document and enrollment host do not match.", 403);

      if (config.hardwareValidationRequired && !config.hardwareValidatedAt)
        return text(
          "Account-driven enrollment has not completed real-device validation for this organisation.",
          403,
        );

      const requestHash = yield* Effect.tryPromise(() => sha256Hex(body)).pipe(
        Effect.catch(() => Effect.succeed("")),
      );

      if (!requestHash) return text("The enrollment request could not be read.", 400);

      const token = bearerToken(request.headers.authorization);

      if (token) {
        const tokenHash = yield* Effect.tryPromise(() => sha256Hex(token)).pipe(
          Effect.catch(() => Effect.succeed("")),
        );

        if (!tokenHash) return text("Invalid enrollment token.", 401);

        const enrollment = yield* db.query.appleByodEnrollment.findFirst({
          where: { tokenHash },
        });
        const now = new Date();

        const problem = enrollment
          ? appleByodTokenProblem({
              organizationId,
              storedOrganizationId: enrollment.organizationId,
              requestHash,
              storedRequestHash: enrollment.requestHash,
              managedAppleAccount: enrollment.managedAppleAccount,
              tokenExpiresAt: enrollment.tokenExpiresAt,
              tokenConsumedAt: enrollment.tokenConsumedAt,
              now,
            })
          : "expired";

        if (!enrollment || problem)
          return text("The enrollment token is invalid or has expired.", 401);

        // `appleByodTokenProblem` returns "account_missing" for a null account,
        // so this path already failed above; the guard only narrows the type.
        if (!enrollment.managedAppleAccount)
          return text("The enrollment token is invalid or has expired.", 401);

        // Single use: only one concurrent redemption can observe one row.
        const claimed = yield* db
          .update(schema.appleByodEnrollment)
          .set({ tokenConsumedAt: now, updatedAt: now })
          .where(
            and(
              eq(schema.appleByodEnrollment.id, enrollment.id),
              eq(schema.appleByodEnrollment.organizationId, organizationId),
              isNull(schema.appleByodEnrollment.tokenConsumedAt),
              gt(schema.appleByodEnrollment.tokenExpiresAt, now),
            ),
          );

        if (claimed.affectedRows !== 1)
          return text("The enrollment token has already been used or has expired.", 401);

        const profile = yield* service
          .getAppleByodEnrollmentProfile({
            organizationId,
            managedAppleAccount: enrollment.managedAppleAccount,
            byodEnrollmentId: enrollment.id,
          })
          .pipe(
            Effect.matchEffect({
              onFailure: (error) => {
                const reference = byodFailureReference();

                return Effect.logWarning("Apple BYOD profile issuance failed", {
                  reference,
                  error,
                }).pipe(
                  Effect.as({
                    ok: false as const,
                    response: byodProfileFailure(error, reference),
                  }),
                );
              },
              onSuccess: (value) => Effect.succeed({ ok: true as const, value }),
            }),
          );

        if (!profile.ok) return profile.response;

        return HttpServerResponse.uint8Array(profile.value.profile, {
          contentType: "application/x-apple-aspen-config",
          headers: {
            "content-disposition": disposition(profile.value.filename),
            "cache-control": "no-store",
            "x-content-type-options": "nosniff",
          },
        });
      }

      // No bearer token: mint a device-bound challenge and ask the client to
      // start the web-authentication session. Expired rows are inert and are
      // left for operational cleanup rather than failing this request.
      const timestamp = new Date();
      const id = ByodEnrollmentId.make();

      yield* db.insert(schema.appleByodEnrollment).values({
        id,
        organizationId,
        requestHash,
        challengeExpiresAt: new Date(timestamp.getTime() + CHALLENGE_TTL_MILLIS),
        createdAt: timestamp,
        updatedAt: timestamp,
      });

      const authorizeUrl = new URL(publicOrigin(request) + "/mdm/apple/byod/authorize");
      authorizeUrl.searchParams.set("challenge", id);

      return HttpServerResponse.empty({
        status: 401,
        headers: {
          "www-authenticate": 'Bearer method="apple-as-web", url="' + authorizeUrl.toString() + '"',
          "cache-control": "no-store",
        },
      });
    }).pipe(
      Effect.catchCause((cause) =>
        Effect.logError("Apple BYOD enrollment request failed", cause).pipe(
          Effect.as(text("The BYOD enrollment service is temporarily unavailable.", 503)),
        ),
      ),
    ),
  ),
);
