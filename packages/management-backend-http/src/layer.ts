import { Effect, Layer, Option, Schema } from "effect";
import { HttpApiClient } from "effect/http-api";
import {
  ManagementBackend,
  ManagementNotSupported,
  UnknownDevice,
  ServerInitiatedUnenrollment,
  InternalServerError,
  MalformedWebhookPayload,
  WebhookNotConfigured,
  WebhookUnauthorized,
} from "@mattrax/management-backend";
import { managementApi } from "./http.ts";

type ManagementError =
  | ManagementNotSupported
  | UnknownDevice
  | InternalServerError
  | WebhookUnauthorized
  | WebhookNotConfigured;

type AppleDeviceEventError = ManagementError | MalformedWebhookPayload;

const managementErrorSchemas = [
  ManagementNotSupported,
  UnknownDevice,
  InternalServerError,
  WebhookUnauthorized,
  WebhookNotConfigured,
] as const;

const managementErrorSchema = Schema.Union([...managementErrorSchemas]);

const appleDeviceEventErrorSchema = Schema.Union([
  MalformedWebhookPayload,
  ...managementErrorSchemas,
]);

const checkinErrorSchema = Schema.Union([
  ServerInitiatedUnenrollment,
  ...managementErrorSchemas,
]);

/**
 * The event endpoint parses its own body, so its declared error union also
 * includes a malformed-payload failure.
 */
const toAppleDeviceEventError = (error: { readonly _tag?: string }): AppleDeviceEventError =>
  Option.getOrElse(Schema.decodeUnknownOption(appleDeviceEventErrorSchema)(error), () => {
    return new InternalServerError();
  });

/**
 * Rebuild a typed error from the wire body.
 *
 * The whole schema is decoded rather than switching on `_tag` so structured
 * fields survive the trip. In particular `recorded` tells the Windows protocol
 * layer that a failure is already in the durable history, which is what stops
 * one backend failure being written twice.
 *
 * Anything unrecognised (a client decode defect, a proxy error page) becomes an
 * `InternalServerError` so callers always see a declared failure.
 */
const toManagementError = (error: { readonly _tag?: string }): ManagementError =>
  Option.getOrElse(Schema.decodeUnknownOption(managementErrorSchema)(error), () => {
    return new InternalServerError();
  });

const toCheckinError = (error: {
  readonly _tag?: string;
}): ManagementError | ServerInitiatedUnenrollment =>
  Option.getOrElse(Schema.decodeUnknownOption(checkinErrorSchema)(error), () => {
    return new InternalServerError();
  });

const normalize = <A, E extends { readonly _tag?: string | undefined }, R>(
  effect: Effect.Effect<A, E, R>,
) => effect.pipe(Effect.mapError(toManagementError));

const normalizeCheckin = <A, E extends { readonly _tag?: string | undefined }, R>(
  effect: Effect.Effect<A, E, R>,
) => effect.pipe(Effect.mapError(toCheckinError));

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

export type ManagementBackendHttpOptions = {
  readonly baseUrl: string;
  /** When set, every webhook request is HMAC-signed. */
  readonly secret?: string;
};

const signRequest = (secret: string, operation: string, payload: Schema.Json | undefined) =>
  Effect.gen(function* () {
    const timestamp = Math.floor(Date.now() / 1000).toString();
    const digest = yield* sha256(JSON.stringify(payload ?? null));
    const signature = yield* hmac(secret, `${operation}.${timestamp}.${digest}`);

    return {
      "x-mattrax-timestamp": timestamp,
      "x-mattrax-signature": signature,
    };
  });

interface WebhookOperationOptions {
  readonly payload?: Schema.Json;
  readonly headers?: Readonly<Record<string, string>>;
}

const CallableSchema = Schema.instanceOf(Function);

const signingClient = <Client extends { ManagementWebhook: Record<string, unknown> }>(
  client: Client,
  secret: string,
): Client =>
  // SAFETY: The generated client exposes one callable operation per webhook endpoint. The proxy delegates each call to that same operation after adding signature headers, so the surface and return types are unchanged; only per-operation property types are erased while wrapping.
  ({
    ...client,
    ManagementWebhook: new Proxy(client.ManagementWebhook, {
      get(target, property) {
        if (!Schema.is(Schema.String)(property)) {
          return undefined;
        }

        const value = target[property];

        if (!Schema.is(CallableSchema)(value)) return value;

        return (options: WebhookOperationOptions = {}) =>
          Effect.flatMap(signRequest(secret, property, options.payload), (headers) =>
            value({
              ...options,
              headers: { ...options.headers, ...headers },
            }),
          );
      },
    }),
  });

export const ManagementBackendHttp = (input: string | ManagementBackendHttpOptions) =>
  Layer.effect(
    ManagementBackend,
    Effect.gen(function* () {
      const options = Schema.is(Schema.String)(input) ? { baseUrl: input } : input;

      if (!options.secret)
        console.error(
          "ManagementBackendHttp has no webhook secret; requests will be unsigned and a correctly configured backend will reject them. Set WEBHOOK_SECRET / MATTRAX_WEBHOOK_SECRET.",
        );
      const raw = yield* HttpApiClient.make(managementApi, { baseUrl: options.baseUrl });
      const client = options.secret ? signingClient(raw, options.secret) : raw;

      return ManagementBackend.of({
        getAppleBootstrapToken: (scope) =>
          client.ManagementWebhook.getAppleBootstrapToken({ payload: { scope } }).pipe(
            Effect.mapError(toManagementError),
          ),
        appleReturnToServiceConfiguration: (scope) =>
          client.ManagementWebhook.appleReturnToServiceConfiguration({
            payload: { scope },
          }).pipe(Effect.mapError(toManagementError)),
        appleDeviceEvent: (scope, event) =>
          client.ManagementWebhook.appleDeviceEvent({ payload: { scope, event } }).pipe(
            Effect.mapError(toAppleDeviceEventError),
          ),

        appleManagementCheckin: (scope) =>
          normalizeCheckin(client.ManagementWebhook.appleManagementCheckin({ payload: { scope } })),

        getAppleDeclarationTokens: (scope) =>
          normalize(client.ManagementWebhook.getAppleDeclarationTokens({ payload: { scope } })),

        getAppleDeclarationItems: (scope) =>
          normalize(client.ManagementWebhook.getAppleDeclarationItems({ payload: { scope } })),

        getAppleDeclaration: (scope, type, identifier) =>
          normalize(
            client.ManagementWebhook.getAppleDeclaration({ payload: { scope, type, identifier } }),
          ),

        getAppleAsset: (identityCertificate, identifier, token) =>
          normalize(
            client.ManagementWebhook.getAppleAsset({
              payload: { identityCertificate, identifier, token },
            }),
          ),

        getAppleManifest: (identityCertificate, identifier, token) =>
          normalize(
            client.ManagementWebhook.getAppleManifest({
              payload: { identityCertificate, identifier, token },
            }),
          ),

        getAppleProfile: (policyId, kind, deviceId) =>
          normalize(
            client.ManagementWebhook.getAppleProfile({ payload: { policyId, kind, deviceId } }),
          ),

        windowsDiscovery: (request) =>
          normalize(client.ManagementWebhook.windowsDiscovery({ payload: request })),

        getWindowsEnrollmentPolicy: (authToken, context) =>
          normalize(
            client.ManagementWebhook.getWindowsEnrollmentPolicy({
              // The caller derives this audit context from verified request
              // metadata. This adapter forwards it unchanged and never reads
              // caller-controlled proxy headers itself.
              payload: {
                authToken,
                tenantToken: context?.tenantToken,
                clientIp: context?.clientIp,
                userAgent: context?.userAgent,
              },
            }),
          ),

        windowsEnroll: (request) =>
          normalize(client.ManagementWebhook.windowsEnroll({ payload: request })),

        windowsManagementCheckin: (scope, request) =>
          normalize(
            client.ManagementWebhook.windowsManagementCheckin({ payload: { scope, request } }),
          ),

        windowsDeviceEvent: (scope, event) =>
          normalize(client.ManagementWebhook.windowsDeviceEvent({ payload: { scope, event } })),
      });
    }),
  );
