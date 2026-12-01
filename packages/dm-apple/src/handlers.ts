import { ByteSize, Cause, Effect, Layer, Schema } from "effect";
import type { HttpApiBuilder } from "effect/http-api";
import type { HttpServerRequest } from "effect/http";
import {
  HttpServerError,
  HttpServerRequest as HttpServerRequestModule,
  HttpServerResponse,
  HttpRouter,
} from "effect/http";
import { AppleAssets } from "./assets.js";
import { AppleCheckin } from "./checkin.js";
import { AppleDdm } from "./ddm.js";
import { AppleFailureLog } from "./failure-log.js";
import { AppleProfiles } from "./profiles.js";
import { AppleRequestIdentity, appleCheckinScope } from "./request.js";
import { AppleSignature } from "./verification.js";
import { MDM_ASSET_CACHE_CONTROL, MDM_PROFILE_CACHE_CONTROL } from "./cache.js";
import { parsePlist, serializePlist, PlistValue } from "@mattrax/plist";
import {
  AuthenticatePlist,
  DeviceUnenrolled,
  GetTokenPlist,
  TokenUpdatePlist,
  UserAuthenticatePlist,
  CheckOutPlist,
  CommandResultPlist,
  DDMStatusReport,
  GetBootstrapTokenPlist,
  SetBootstrapTokenPlist,
  ReturnToServicePlist,
  appleReturnToServiceResponse,
  resolveCheckinChannel,
  appleWatchAuthenticate,
} from "./schema.js";
import { AppleMdmConfig } from "./config.js";
import { verifyAppleWatchPairingToken } from "./tokens.js";
import type { appleMdmApi } from "./domain.js";
import type { CheckinScope } from "@mattrax/management-backend";

const PlistDictionary = Schema.Record(Schema.String, PlistValue);

/** Apple check-in and command-result plists are small; cap them before CMS verification. */
export const APPLE_MDM_MAX_BODY_SIZE = ByteSize.mebibytes(1);

const json = (body: Schema.Json, status = 200) => HttpServerResponse.jsonUnsafe(body, { status });

/** Log only the failure message; request headers and tokens stay out of logs. */
const failureMessage = (error: unknown) =>
  error instanceof Error ? error.message : "Unknown Apple MDM failure";

function plistField(value: PlistValue, key: string): PlistValue | undefined {
  if (!Schema.is(PlistDictionary)(value)) return undefined;

  return value[key];
}

function plistString(value: PlistValue, key: string): string | undefined {
  const field = plistField(value, key);

  return Schema.is(Schema.String)(field) ? field : undefined;
}

const decodeBase64 = (value: string): Uint8Array => {
  const cleaned = value.replaceAll(/\s/g, "");
  const padded = cleaned.padEnd(cleaned.length + ((4 - (cleaned.length % 4)) % 4), "=");
  const binary = atob(padded);

  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
};

const commandBytes = (command: {
  commandUUID: string;
  requestType: string;
  payload: PlistValue;
}) => {
  const entries: Array<[string, PlistValue]> = [["RequestType", command.requestType]];

  if (Schema.is(PlistDictionary)(command.payload)) {
    for (const [key, value] of Object.entries(command.payload)) {
      if (key !== "RequestType") entries.push([key, value]);
    }
  }

  return serializePlist({
    CommandUUID: command.commandUUID,
    Command: Object.fromEntries(entries),
  });
};

export const appleMdmHandlers = (handlers: HttpApiBuilder.Handlers.FromGroup<typeof appleMdmApi>) =>
  handlers.handle("enroll", () =>
    // Enrollment profiles must be tenant-scoped and carry a bound SCEP
    // challenge. The product issues them through /v1/enrollment/:id; the raw
    // worker endpoint cannot safely mint an identity certificate.
    Effect.succeed(
      HttpServerResponse.text("Use the tenant enrollment link to enroll this device.", {
        status: 410,
      }),
    ),
  );

/**
 * Request metadata for the audit log. The address is computed once by the
 * deployment boundary (`apps/cloud` applies the rate limiter's trusted-proxy
 * policy) and arrives as a header the caller cannot set.
 */
const headerString = (value: string | string[] | undefined): string | undefined =>
  Schema.is(Schema.String)(value) ? value.trim() || undefined : value?.[0]?.trim() || undefined;

/** A failed check-in must be attributable without trusting device input. */
type CheckinFailure = {
  phase: string;
  code: string;
  udid?: string;
  userId?: string;
};

// Raw MDM checkin/command handler — registered outside HttpApiBuilder so that
// Apple's "application/x-apple-aspen-mdm-checkin" / "application/x-apple-aspen-mdm"
// content types pass through without a 415 from the framework.
function handleMdm(request: HttpServerRequest.HttpServerRequest, maxBodySize: ByteSize.ByteSize) {
  const clientIp = headerString(request.headers["x-mattrax-client-address"]);

  const userAgent = headerString(request.headers["user-agent"])?.slice(0, 512);

  const identityCertificate = headerString(request.headers["x-device-identity-certificate"]);

  const identityCertificateSerial = headerString(
    request.headers["x-device-identity-certificate-serial"],
  );

  const failure: CheckinFailure = { phase: "signature", code: "request_failed" };

  // The verified signature is authoritative when trust is wired; the forwarded
  // header is the fallback. Both are captured so the failure recorder can name
  // the identity certificate even when the payload never parsed.
  let identityFingerprint = headerString(request.headers["x-device-identity-certificate-sha256"]);

  let identitySerial = identityCertificateSerial;

  const fail = (phase: string, code: string) => {
    failure.phase = phase;
    failure.code = code;
  };

  return Effect.gen(function* () {
    const signature = yield* AppleSignature;
    const checkin = yield* AppleCheckin;
    const ddm = yield* AppleDdm;
    const failureLog = yield* AppleFailureLog;

    const handle = Effect.gen(function* () {
      fail("body", "body_read_failed");
      const buf = yield* request.arrayBuffer.pipe(
        Effect.provideService(HttpServerRequestModule.MaxBodySize, maxBodySize),
      );

      const verifiedSignature = yield* signature.verifyDeviceSignature({
        signature: request.headers["mdm-signature"],
        body: buf,
        identityCertificateSubject: identityCertificate,
        identityCertificateSerial,
        identityCertificateFingerprintSha256:
          request.headers["x-device-identity-certificate-sha256"],
      });

      identityFingerprint = verifiedSignature?.fingerprintSha256 ?? identityFingerprint;
      // Prefer the serial from the verified CMS signer (canonical lowercase hex)
      // over the forwarded header, which is only checked when trust is wired.
      identitySerial = verifiedSignature?.serial ?? identityCertificateSerial;

      // Everything below this point can build a check-in scope or attribute a
      // failure. Provide the verified identity once as a request service rather
      // than threading it through every service method.
      return yield* Effect.gen(function* () {
        fail("checkin", "invalid_plist");
        const text = new TextDecoder().decode(buf);
        const plist = yield* parsePlist(text);

        const messageType = plistString(plist, "MessageType");
        const status = plistField(plist, "Status");

        // Device enrollments report UDID; Apple User Enrollment reports the
        // per-enrollment identifier instead, and the user channel adds UserID (or
        // EnrollmentUserID for a user enrollment).
        const channel = resolveCheckinChannel({
          UDID: plistString(plist, "UDID"),
          EnrollmentID: plistString(plist, "EnrollmentID"),
          UserID: plistString(plist, "UserID"),
          EnrollmentUserID: plistString(plist, "EnrollmentUserID"),
          UserShortName: plistString(plist, "UserShortName"),
          UserLongName: plistString(plist, "UserLongName"),
        });

        // Attribution for a later failure: the identity certificate proves the
        // tenant, and the channel (when the payload parsed) names the device.
        failure.udid = channel?.deviceIdentifier;
        failure.userId = channel?.kind === "user" ? channel.userId : undefined;

        // The verified identity and audit fields are provided as a request
        // service below; the scope reads them once instead of taking them
        // positionally at every service call.
        let checkinScope: CheckinScope | null = null;
        if (channel) checkinScope = yield* appleCheckinScope(channel);

        if (messageType) {
          switch (messageType) {
            case "Authenticate": {
              fail("authenticate", "invalid_authenticate");

              const auth = yield* Schema.decodeUnknownEffect(AuthenticatePlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              // Apple Watch has no standalone enrolment. Apple's flow is: the
              // watch's first Authenticate is answered with a 403 that carries
              // a random security token, the paired iPhone exchanges that token
              // for a signed pairing token through GetToken, and the watch
              // retries with PAIRING_TOKEN. Rejecting the first attempt this
              // way is the documented handshake, not a generic failure.
              const watch = appleWatchAuthenticate(auth);
              let watchPairing: { phoneUdid: string; watchUdid: string } | undefined;

              if (watch.isWatch) {
                const securityToken = crypto.randomUUID();

                if (!watch.pairingToken)
                  return json(
                    {
                      code: "com.apple.watch.pairing.token.missing",
                      description: "The Apple Watch enrolment is missing its pairing token.",
                      details: { "security-token": securityToken },
                      message:
                        "Start Apple Watch enrolment from the paired iPhone. The watch needs a pairing token from the iPhone's MDM server.",
                    },
                    403,
                  );

                const config = yield* AppleMdmConfig;

                if (!config.authSecret)
                  return HttpServerResponse.empty({ status: 500 });

                const pairing = yield* Effect.tryPromise({
                  try: () =>
                    verifyAppleWatchPairingToken(config.authSecret!, watch.pairingToken!, {
                      watchUdid: auth.UDID,
                    }),
                  catch: (cause) => new Error(String(cause)),
                });

                if (!pairing)
                  return json(
                    {
                      // Apple documents only the missing-token error. Reusing it
                      // makes the watch restart the pairing flow instead of
                      // failing with an undocumented code.
                      code: "com.apple.watch.pairing.token.missing",
                      description: "The Apple Watch pairing token is invalid or expired.",
                      details: { "security-token": securityToken },
                      message:
                        "The Apple Watch pairing token was rejected. Start pairing again from the iPhone.",
                    },
                    403,
                  );

                watchPairing = {
                  phoneUdid: pairing.phoneUdid,
                  watchUdid: pairing.watchUdid,
                };
              }

              // An ADE device can receive its tenant's signed enrollment profile
              // directly from the check-in response, which removes the manual
              // profile install from the Setup Assistant flow. The signed URL
              // remains the canonical fallback, so no payload is valid here.
              const result = yield* checkin.handleAuthenticate(auth, watchPairing);

              if (!result?.enrollmentProfile) return HttpServerResponse.empty({ status: 200 });

              return HttpServerResponse.text(
                yield* serializePlist({
                  EnrollmentProfile: decodeBase64(result.enrollmentProfile),
                } satisfies PlistValue),
                { contentType: "application/xml" },
              );
            }

            case "TokenUpdate": {
              fail("token_update", "invalid_token_update");

              const update = yield* Schema.decodeUnknownEffect(TokenUpdatePlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              yield* checkin.handleTokenUpdate(update);

              return HttpServerResponse.empty({ status: 200 });
            }

            case "CheckOut": {
              fail("checkout", "invalid_checkout");

              const checkout = yield* Schema.decodeUnknownEffect(CheckOutPlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              yield* checkin.handleCheckOut(checkout);

              return HttpServerResponse.empty({ status: 200 });
            }

            case "DeclarativeManagement": {
              fail("declaration", "invalid_declaration");

              const endpoint = plistString(plist, "Endpoint");

              if (!checkinScope) return HttpServerResponse.empty({ status: 400 });

              if (endpoint === "tokens") {
                const tokens = yield* ddm.handleDeclarativeTokens(checkinScope);

                return json(tokens);
              }

              if (endpoint === "declaration-items") {
                const items = yield* ddm.handleDeclarationItems(checkinScope);

                return json(items);
              }

              if (endpoint === "status") {
                fail("declaration_status", "invalid_ddm_status");

                const data = plistString(plist, "Data");

                if (data === undefined) return HttpServerResponse.empty({ status: 400 });

                const parsed = yield* Effect.try({
                  try: () =>
                    Schema.decodeUnknownSync(Schema.Json)(
                      JSON.parse(new TextDecoder().decode(decodeBase64(data))),
                    ),
                  catch: (cause) => new Error(`Invalid DDM status report: ${String(cause)}`),
                });

                const decoded = yield* Schema.decodeUnknownEffect(DDMStatusReport)(parsed).pipe(
                  Effect.mapError((err) => new Error(String(err))),
                );

                yield* checkin.handleStatusReport(checkinScope, decoded);

                return HttpServerResponse.empty({ status: 200 });
              }

              if (endpoint !== undefined && endpoint.startsWith("declaration/")) {
                const parts = endpoint.split("/");

                if (parts.length !== 3) return HttpServerResponse.empty({ status: 400 });
                const [, type, identifier] = parts;

                if (type === undefined || identifier === undefined)
                  return HttpServerResponse.empty({ status: 400 });

                if (!["activation", "configuration", "asset", "management"].includes(type))
                  return HttpServerResponse.empty({ status: 404 });
                const decl = yield* ddm.handleDeclaration(checkinScope, type, identifier);

                return json(decl);
              }

              return HttpServerResponse.empty({ status: 404 });
            }

            case "SetBootstrapToken": {
              fail("bootstrap_token", "invalid_bootstrap_token");

              const token = yield* Schema.decodeUnknownEffect(SetBootstrapTokenPlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              // Bootstrap token escrow is a device-level secret; Apple never sends
              // it on a user channel and a user connection must not write one.
              if (channel?.kind === "user") return HttpServerResponse.empty({ status: 400 });

              yield* checkin.handleSetBootstrapToken(
                token.BootstrapToken ?? "",
                token.UDID ?? token.EnrollmentID,
              );

              return HttpServerResponse.empty({ status: 200 });
            }

            case "GetBootstrapToken": {
              fail("bootstrap_token", "invalid_bootstrap_token");

              const bootstrap = yield* Schema.decodeUnknownEffect(GetBootstrapTokenPlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              if (channel?.kind === "user") return HttpServerResponse.empty({ status: 400 });

              const value = yield* checkin.handleGetBootstrapToken(
                bootstrap.UDID ?? bootstrap.EnrollmentID,
              );

              if (!value) return HttpServerResponse.empty({ status: 200 });
              const binary = Uint8Array.from(atob(value), (char) => char.charCodeAt(0));

              return HttpServerResponse.text(yield* serializePlist({ BootstrapToken: binary }), {
                contentType: "application/xml",
              });
            }

            case "GetToken": {
              // `GetToken` covers Managed Apple Account access (`com.apple.maid`)
              // and Apple Watch pairing. Mattrax only issues the watch pairing
              // token: the MAID JWT needs the ABM-assigned server UUID and Apple's
              // registered signing certificate, which this deployment does not
              // have. Apple requires a 400 for a service type the server does not
              // support.
              const token = yield* Schema.decodeUnknownEffect(GetTokenPlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              const result = yield* checkin.handleGetToken(token);

              if (!result) return HttpServerResponse.empty({ status: 400 });

              return HttpServerResponse.text(
                yield* serializePlist({
                  TokenData: new TextEncoder().encode(result.tokenData),
                } satisfies PlistValue),
                { contentType: "application/xml" },
              );
            }

            case "ReturnToService": {
              fail("return_to_service", "invalid_return_to_service");

              yield* Schema.decodeUnknownEffect(ReturnToServicePlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              // Setup Assistant runs on the device channel only.
              if (channel?.kind === "user") return HttpServerResponse.empty({ status: 400 });

              if (!checkinScope) return HttpServerResponse.empty({ status: 400 });

              const configuration = yield* checkin.handleReturnToService(checkinScope);
              const response = appleReturnToServiceResponse(configuration);

              return HttpServerResponse.text(yield* serializePlist({ ReturnToService: response }), {
                contentType: "application/xml",
              });
            }

            case "UserAuthenticate": {
              fail("user_authenticate", "invalid_user_authenticate");

              const auth = yield* Schema.decodeUnknownEffect(UserAuthenticatePlist)(plist).pipe(
                Effect.mapError((err) => new Error(String(err))),
              );

              const result = yield* checkin.handleUserAuthenticate(auth);

              // 410 tells the client not to manage this user for the rest of the
              // login session.
              if (!result) return HttpServerResponse.empty({ status: 410 });

              // Both branches build a string-keyed dictionary, which is a plist
              // value without narrowing.
              const body: PlistValue =
                result.digestChallenge !== undefined
                  ? { DigestChallenge: result.digestChallenge }
                  : { AuthToken: result.authToken ?? "" };

              return HttpServerResponse.text(yield* serializePlist(body), {
                contentType: "application/xml",
              });
            }

            default:
              return HttpServerResponse.empty({ status: 400 });
          }
        }

        if (status !== undefined) {
          fail("command_result", "invalid_command_result");

          const result = yield* Schema.decodeUnknownEffect(CommandResultPlist)(plist).pipe(
            Effect.mapError((err) => new Error(String(err))),
          );

          if (result.CommandUUID) {
            yield* checkin.handleCommandResult(result);
          }

          if (!checkinScope) return HttpServerResponse.empty({ status: 200 });
          const command = yield* checkin.handleCheckin(checkinScope);

          if (!command) return HttpServerResponse.empty({ status: 200 });

          return HttpServerResponse.text(yield* commandBytes(command), {
            contentType: "application/xml",
          });
        }

        if (!checkinScope) return HttpServerResponse.empty({ status: 400 });
        const command = yield* checkin.handleCheckin(checkinScope);

        if (!command) {
          const empty = yield* serializePlist({});

          return HttpServerResponse.text(empty, { contentType: "application/xml" });
        }

        return HttpServerResponse.text(yield* commandBytes(command), {
          contentType: "application/xml",
        });
      }).pipe(
        Effect.provideService(
          AppleRequestIdentity,
          AppleRequestIdentity.make({
            identityCertificate,
            identityCertificateFingerprintSha256: identityFingerprint,
            identityCertificateSerial: identitySerial,
            clientIp,
            userAgent,
          }),
        ),
      );
    });

    return yield* handle.pipe(
      Effect.matchEffect({
        onSuccess: (value) => Effect.succeed(value),
        onFailure: (err) =>
          Effect.gen(function* () {
            if (
              HttpServerError.isHttpServerError(err) &&
              err.reason._tag === "RequestParseError" &&
              err.reason.reason === "BodyTooLarge"
            )
              return HttpServerResponse.empty({ status: 413 });

            if (err instanceof DeviceUnenrolled) return HttpServerResponse.empty({ status: 410 });

            // A rejected check-in is a security event: record which device,
            // which protocol step and why. The write is best effort and never
            // changes the empty 400 Apple expects.
            yield* failureLog
              .recordFailure({
                code: failure.code,
                phase: failure.phase,
                message: err instanceof Error ? `${err.name}: ${err.message}` : String(err),
                udid: failure.udid,
                userId: failure.userId,
                identityCertificate,
                identityCertificateFingerprintSha256: identityFingerprint,
                identityCertificateSerial: identitySerial,
                clientIp,
                userAgent,
              })
              .pipe(
                Effect.catchCauseIf(
                  (cause) => !Cause.hasInterrupts(cause),
                  () => Effect.void,
                ),
              ) as Effect.Effect<void>;

            yield* Effect.logError("Apple MDM check-in failed", {
              code: failure.code,
              phase: failure.phase,
              error: failureMessage(err),
            });

            return HttpServerResponse.empty({ status: 400 });
          }),
      }),
    );
  });
}

function handleAsset(request: HttpServerRequest.HttpServerRequest) {
  return Effect.gen(function* () {
    const assets = yield* AppleAssets;

    const identityCertificate = request.headers["x-device-identity-certificate"];

    const url = new URL(request.url, "http://localhost");
    const identifier = url.pathname.replace("/mdm/apple/assets/", "");

    if (!identifier) return HttpServerResponse.empty({ status: 404 });

    const token = url.searchParams.get("token") ?? undefined;
    const asset = yield* assets.handleAsset(identityCertificate, identifier, token);

    if (!asset) return HttpServerResponse.empty({ status: 404 });

    return HttpServerResponse.uint8Array(asset.content, {
      contentType: asset.contentType,
      headers: { "Cache-Control": MDM_ASSET_CACHE_CONTROL },
    });
  }).pipe(
    Effect.tapError((err) =>
      Effect.logError("Apple MDM asset request failed", { error: failureMessage(err) }),
    ),
    Effect.match({
      onSuccess: (val) => val,
      onFailure: () => HttpServerResponse.empty({ status: 500 }),
    }),
  );
}

/**
 * The OTA manifest an iPhone/iPad downloads for an uploaded `.ipa`.
 *
 * `InstallApplication` only accepts a `ManifestURL`, so Mattrax hosts the
 * plist itself. The URL carries a signed, device-bound token and the manifest
 * points at the same signed asset endpoint the package is served from.
 */
function handleManifest(request: HttpServerRequest.HttpServerRequest) {
  return Effect.gen(function* () {
    const assets = yield* AppleAssets;
    const url = new URL(request.url, "http://localhost");
    const prefix = "/mdm/apple/manifests/";

    if (!url.pathname.startsWith(prefix)) return HttpServerResponse.empty({ status: 404 });

    // The route is unauthenticated until the signed token is verified, so a
    // malformed escape must be a plain 404 rather than a thrown URIError.
    const rawIdentifier = url.pathname.slice(prefix.length);

    let identifier: string;

    try {
      identifier = decodeURIComponent(rawIdentifier);
    } catch {
      return HttpServerResponse.empty({ status: 404 });
    }

    if (!identifier) return HttpServerResponse.empty({ status: 404 });

    const manifest = yield* assets.handleManifest(
      request.headers["x-device-identity-certificate"],
      identifier,
      url.searchParams.get("token") ?? undefined,
    );

    if (!manifest) return HttpServerResponse.empty({ status: 404 });

    return HttpServerResponse.uint8Array(manifest.content, {
      contentType: manifest.contentType,
      headers: { "Cache-Control": MDM_ASSET_CACHE_CONTROL },
    });
  }).pipe(
    Effect.tapError((err) =>
      Effect.logError("Apple MDM manifest request failed", { error: failureMessage(err) }),
    ),
    Effect.match({
      onSuccess: (value) => value,
      onFailure: () => HttpServerResponse.empty({ status: 500 }),
    }),
  );
}

// DDM `ProfileURL` targets. Signed URLs authenticate without the MDM check-in
// identity certificate, because Declarative Management fetches them directly.
function handleProfile(request: HttpServerRequest.HttpServerRequest) {
  return Effect.gen(function* () {
    const profiles = yield* AppleProfiles;
    const url = new URL(request.url, "http://localhost");
    const prefix = "/mdm/apple/profiles/";

    if (!url.pathname.startsWith(prefix)) return HttpServerResponse.empty({ status: 404 });

    const [deviceToken, policyId, kind] = url.pathname
      .slice(prefix.length)
      .split("/")
      .map((part) => decodeURIComponent(part));

    if (!deviceToken || !policyId || !kind) return HttpServerResponse.empty({ status: 404 });

    const expiresAtRaw = url.searchParams.get("expiresAt");
    const expiresAt = expiresAtRaw && /^\d+$/.test(expiresAtRaw) ? Number(expiresAtRaw) : undefined;

    const profile = yield* profiles.handleProfile(
      deviceToken,
      policyId,
      kind,
      url.searchParams.get("token") ?? undefined,
      url.searchParams.get("deviceId") ?? undefined,
      expiresAt,
    );

    if (!profile) return HttpServerResponse.empty({ status: 404 });

    return HttpServerResponse.uint8Array(profile.content, {
      contentType: profile.contentType,
      headers: {
        "Cache-Control": MDM_PROFILE_CACHE_CONTROL,
        "Content-Disposition": `attachment; filename="${policyId}.mobileconfig"`,
      },
    });
  }).pipe(
    Effect.tapError((err) =>
      Effect.logError("Apple MDM profile request failed", { error: failureMessage(err) }),
    ),
    Effect.match({
      onSuccess: (val) => val,
      onFailure: () => HttpServerResponse.empty({ status: 500 }),
    }),
  );
}

/** The raw check-in/command route, composed from the check-in and DDM slices. */
export const appleMdmMdmRoutesWith = (maxBodySize = APPLE_MDM_MAX_BODY_SIZE) =>
  HttpRouter.add("PUT", "/mdm/apple/mdm", (request) => handleMdm(request, maxBodySize));

/**
 * DDM asset delivery on its own. It requires only `AppleAssets`, so it can be
 * composed and tested without the check-in, DDM or profile graph.
 */
export const appleMdmAssetRoutes = HttpRouter.add(
  "GET",
  "/mdm/apple/assets/:identifier",
  handleAsset,
);

export const appleMdmManifestRoutes = HttpRouter.add(
  "GET",
  "/mdm/apple/manifests/:identifier",
  handleManifest,
);

export const appleMdmProfileRoutes = HttpRouter.add(
  "GET",
  "/mdm/apple/profiles/:deviceToken/:policyId/:kind",
  handleProfile,
);

export const appleMdmRoutesWith = (maxBodySize = APPLE_MDM_MAX_BODY_SIZE) =>
  Layer.mergeAll(
    appleMdmMdmRoutesWith(maxBodySize),
    appleMdmAssetRoutes,
    appleMdmManifestRoutes,
    appleMdmProfileRoutes,
  );

export const appleMdmRoutes = appleMdmRoutesWith();
