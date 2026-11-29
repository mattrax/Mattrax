import { Effect, Option, Schema } from "effect";
import type { HttpApiBuilder } from "effect/http-api";
import { HttpServerResponse } from "effect/http";
import type { HttpServerRequest } from "effect/http/HttpServerRequest";
import {
  AppleDeviceEvent,
  CheckinScope,
  InternalServerError,
  MalformedWebhookPayload,
  ManagementBackend,
  WebhookNotConfigured,
  WebhookUnauthorized,
} from "@mattrax/management-backend";
import type { managementWebhookGroup } from "./http.ts";

const encoder = new TextEncoder();

const toHex = (bytes: ArrayBuffer) =>
  Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("");

const sha256 = (value: string) =>
  Effect.promise(() => crypto.subtle.digest("SHA-256", encoder.encode(value))).pipe(
    Effect.map(toHex),
  );

const hmac = (secret: string, value: string) =>
  Effect.gen(function* () {
    const key = yield* Effect.promise(() =>
      crypto.subtle.importKey(
        "raw",
        encoder.encode(secret),
        { name: "HMAC", hash: "SHA-256" },
        false,
        ["sign"],
      ),
    );

    return toHex(
      yield* Effect.promise(() => crypto.subtle.sign("HMAC", key, encoder.encode(value))),
    );
  });

const timingSafeEqual = (left: string, right: string) => {
  const a = encoder.encode(left);
  const b = encoder.encode(right);

  if (a.length !== b.length) return false;
  let difference = 0;

  for (let index = 0; index < a.length; index++) difference |= a[index] ^ b[index];

  return difference === 0;
};

/**
 * Check everything that does not depend on the body: configuration, header
 * presence and shape, and timestamp freshness.
 *
 * The HMAC itself needs the decoded body because the signature covers the
 * canonical JSON, so a caller with a well-shaped signature still reaches
 * payload parsing. Everything cheap is rejected first, so a caller without
 * real credentials normally learns nothing about the payload schema, and each
 * failure maps to its own typed error and HTTP status instead of one
 * indistinguishable 500. Nothing here logs or returns a header value or the
 * secret.
 */
type Envelope = {
  readonly timestamp: string;
  readonly signature: string;
  readonly secret: string;
};

const verifyEnvelope = (
  request: HttpServerRequest,
  operation: string,
  secret: string | undefined,
): Effect.Effect<Envelope, WebhookUnauthorized | WebhookNotConfigured> =>
  Effect.gen(function* () {
    // Authentication must fail closed. A deployment that forgets to configure
    // `WEBHOOK_SECRET` must not accept anonymous management traffic, so every
    // request errors with a logged configuration failure instead.
    if (!secret) {
      yield* Effect.logError(
        "Management webhook rejected: WEBHOOK_SECRET is not configured. Set the same secret on the gateway and this backend.",
        { operation },
      );

      return yield* Effect.fail(new WebhookNotConfigured());
    }

    const timestamp = request.headers["x-mattrax-timestamp"];
    const signature = request.headers["x-mattrax-signature"];

    if (!timestamp || !signature) {
      yield* Effect.logWarning("Management webhook rejected", {
        operation,
        reason: "missing-credentials",
      });

      return yield* Effect.fail(new WebhookUnauthorized({ reason: "missing-credentials" }));
    }

    const issuedAt = Number(timestamp);

    if (!Number.isFinite(issuedAt) || Math.abs(Date.now() / 1000 - issuedAt) > 300) {
      yield* Effect.logWarning("Management webhook rejected", {
        operation,
        reason: "stale-timestamp",
      });

      return yield* Effect.fail(new WebhookUnauthorized({ reason: "stale-timestamp" }));
    }

    // The scheme fixes the shape (lowercase hex SHA-256), so reject garbage
    // before it can reach body parsing.
    if (!/^[0-9a-f]{64}$/.test(signature)) {
      yield* Effect.logWarning("Management webhook rejected", {
        operation,
        reason: "invalid-signature",
      });

      return yield* Effect.fail(new WebhookUnauthorized({ reason: "invalid-signature" }));
    }

    return { timestamp, signature, secret };
  });

/** Verify the HMAC once the body is decoded and canonicalised. */
const verifyHmac = <Payload>(
  envelope: Envelope,
  operation: string,
  payload: Payload,
): Effect.Effect<void, WebhookUnauthorized> =>
  Effect.gen(function* () {
    const digest = yield* sha256(JSON.stringify(payload ?? null));

    const expected = yield* hmac(
      envelope.secret,
      `${operation}.${envelope.timestamp}.${digest}`,
    );

    if (!timingSafeEqual(expected, envelope.signature)) {
      // Log that a signature was rejected, never the signature or expected
      // value: both would let a reader forge a valid request.
      yield* Effect.logWarning("Management webhook rejected", {
        operation,
        reason: "invalid-signature",
      });

      return yield* Effect.fail(new WebhookUnauthorized({ reason: "invalid-signature" }));
    }
  });

const verifySignature = <Payload>(
  request: HttpServerRequest,
  operation: string,
  payload: Payload,
  secret: string | undefined,
): Effect.Effect<void, WebhookUnauthorized | WebhookNotConfigured> =>
  verifyEnvelope(request, operation, secret).pipe(
    Effect.flatMap((envelope) => verifyHmac(envelope, operation, payload)),
  );

export type ManagementWebhookOptions = {
  /**
   * Shared HMAC secret. Required: when unset every webhook request is rejected
   * with the typed `WebhookNotConfigured` error (HTTP 503) so authentication
   * can never fail open.
   */
  readonly secret?: string;
};

export const managementWebhookHandlers = (
  handlers: HttpApiBuilder.Handlers.FromGroup<typeof managementWebhookGroup>,
  options: ManagementWebhookOptions = {},
) =>
  handlers
    .handleRaw("appleDeviceEvent", ({ request }) =>
      Effect.gen(function* () {
        // Reject a malformed envelope before reading or parsing the body so a
        // caller without real credentials is reported as 401 rather than
        // getting a payload-shape answer. A well-shaped signature still reaches
        // parsing; that is unavoidable because the HMAC covers the decoded
        // body.
        const envelope = yield* verifyEnvelope(request, "appleDeviceEvent", options.secret);

        const body = yield* request.arrayBuffer.pipe(
          Effect.mapError(() => new InternalServerError()),
        );

        let json: unknown;

        try {
          json = JSON.parse(new TextDecoder().decode(body));
        } catch {
          return yield* Effect.fail(new MalformedWebhookPayload({ reason: "invalid-json" }));
        }

        const payload = Option.getOrUndefined(
          Schema.decodeUnknownOption(Schema.Struct({ scope: CheckinScope, event: AppleDeviceEvent }))(
            json,
          ),
        );

        if (!payload)
          return yield* Effect.fail(new MalformedWebhookPayload({ reason: "invalid-payload" }));

        yield* verifyHmac(envelope, "appleDeviceEvent", payload);
        const backend = yield* ManagementBackend;

        const result = yield* backend.appleDeviceEvent(payload.scope, payload.event);

        // Preserve the historical empty 204 for the common case. Only a backend
        // with an inline ADE profile returns a body.
        return result?.enrollmentProfile
          ? HttpServerResponse.jsonUnsafe(result)
          : HttpServerResponse.empty({ status: 204 });
      }),
    )
    .handle("appleManagementCheckin", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "appleManagementCheckin", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.appleManagementCheckin(payload.scope);
      }),
    )
    .handle("getAppleBootstrapToken", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleBootstrapToken", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.getAppleBootstrapToken(payload.scope);
      }),
    )
    .handle("appleReturnToServiceConfiguration", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(
          request,
          "appleReturnToServiceConfiguration",
          payload,
          options.secret,
        );
        const backend = yield* ManagementBackend;

        return yield* backend.appleReturnToServiceConfiguration(payload.scope);
      }),
    )
    .handle("getAppleDeclarationTokens", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleDeclarationTokens", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.getAppleDeclarationTokens(payload.scope);
      }),
    )
    .handle("getAppleDeclarationItems", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleDeclarationItems", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.getAppleDeclarationItems(payload.scope);
      }),
    )
    .handle("getAppleDeclaration", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleDeclaration", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.getAppleDeclaration(payload.scope, payload.type, payload.identifier);
      }),
    )
    .handle("getAppleAsset", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleAsset", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.getAppleAsset(
          payload.identityCertificate,
          payload.identifier,
          payload.token,
        );
      }),
    )
    .handle("getAppleManifest", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleManifest", payload, options.secret);
        const backend = yield* ManagementBackend;

        if (!backend.getAppleManifest) return null;

        return yield* backend.getAppleManifest(
          payload.identityCertificate,
          payload.identifier,
          payload.token,
        );
      }),
    )
    .handle("getAppleProfile", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getAppleProfile", payload, options.secret);
        const backend = yield* ManagementBackend;

        if (!backend.getAppleProfile) return null;

        return yield* backend.getAppleProfile(payload.policyId, payload.kind, payload.deviceId);
      }),
    )
    .handle("windowsDiscovery", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "windowsDiscovery", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.windowsDiscovery(payload);
      }),
    )
    .handle("getWindowsEnrollmentPolicy", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "getWindowsEnrollmentPolicy", payload, options.secret);
        const backend = yield* ManagementBackend;

        // The signature authenticates the audit metadata supplied by the
        // trusted Mattrax gateway after it verified the enrollment request.
        return yield* backend.getWindowsEnrollmentPolicy(payload.authToken, {
          tenantToken: payload.tenantToken,
          clientIp: payload.clientIp,
          userAgent: payload.userAgent,
        });
      }),
    )
    .handle("windowsEnroll", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "windowsEnroll", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.windowsEnroll(payload);
      }),
    )
    .handle("windowsManagementCheckin", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "windowsManagementCheckin", payload, options.secret);
        const backend = yield* ManagementBackend;

        return yield* backend.windowsManagementCheckin(payload.scope, payload.request);
      }),
    )
    .handle("windowsDeviceEvent", ({ request, payload }) =>
      Effect.gen(function* () {
        yield* verifySignature(request, "windowsDeviceEvent", payload, options.secret);
        const backend = yield* ManagementBackend;
        yield* backend.windowsDeviceEvent(payload.scope, payload.event);
      }),
    );
