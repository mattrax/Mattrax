import type { DeviceId, PolicyId } from "@mattrax/crypto";
import type { Effect } from "effect";
import { Schema, Context } from "effect";
import type { HttpClient } from "effect/http";
import {
  WindowsEnrollmentResult,
  WindowsFailurePhase,
  WindowsFailureReport,
} from "@mattrax/dm-windows/port";
import {
  WindowsManagementRequest,
  WindowsManagementResponse,
  WindowsSyncMLCommand,
  WindowsSyncMLEntry,
  WindowsSyncMLItem,
  WindowsSyncMLMeta,
  WindowsSyncMLSource,
  WindowsSyncMLTarget,
} from "@mattrax/dm-windows/syncml-schema";

/**
 * Device-facing management work may emit an audit webhook, so every
 * implementation can resolve the outbound client from the request context.
 */
type ManagementBackendEffect<A, E = never> = Effect.Effect<A, E, HttpClient.HttpClient>;

export class ManagementNotSupported extends Schema.TaggedError<ManagementNotSupported>()(
  "ManagementNotSupported",
  {},
) {}

/**
 * The device, tenant or certificate could not be resolved.
 *
 * `recorded` is set by the Windows backend when the same fault has already been
 * written to the durable failure history, so the protocol layer does not append
 * a duplicate row for an unattributable failure it knows nothing about.
 */
export class UnknownDevice extends Schema.TaggedError<UnknownDevice>()("UnknownDevice", {
  recorded: Schema.optional(Schema.Boolean),
}) {}

export class ServerInitiatedUnenrollment extends Schema.TaggedError<ServerInitiatedUnenrollment>()(
  "ServerInitiatedUnenrollment",
  {},
) {}

/** A backend-side failure; `recorded` has the same meaning as on `UnknownDevice`. */
export class InternalServerError extends Schema.TaggedError<InternalServerError>()(
  "InternalServerError",
  {
    recorded: Schema.optional(Schema.Boolean),
  },
) {}

/**
 * The webhook request could not be authenticated: a signature header is
 * missing, the timestamp is outside the accepted window, or the signature does
 * not match the body.
 *
 * This is a caller/credential fault, not a backend outage, so it is sent as
 * HTTP 401 and carries a stable reason an operator can act on. The signature,
 * timestamp and secret are never echoed or logged.
 */
export class WebhookUnauthorized extends Schema.TaggedError<WebhookUnauthorized>()(
  "WebhookUnauthorized",
  {
    reason: Schema.Literals(["missing-credentials", "stale-timestamp", "invalid-signature"]),
  },
) {}

/**
 * Verified request metadata recorded in the audit log. It is never part of the
 * device payload: the deployment boundary derives both fields, and a device
 * cannot assert either.
 */
export const AuditContext = Schema.Struct({
  /** Verified client address, after the deployment's trusted-proxy policy. */
  clientIp: Schema.optional(Schema.String),
  /** Bounded request `User-Agent`; audit only. */
  userAgent: Schema.optional(Schema.String),
});

export type AuditContext = typeof AuditContext.Type;

/**
 * This backend has no webhook secret configured, so it cannot authenticate any
 * request. That is a deployment fault rather than an outage of the backend's
 * dependencies, so it is sent as HTTP 503 and named separately from
 * `InternalServerError`.
 */
export class WebhookNotConfigured extends Schema.TaggedError<WebhookNotConfigured>()(
  "WebhookNotConfigured",
  {},
) {}

/**
 * The request body is not valid JSON or does not decode to the endpoint's
 * payload. Sent as HTTP 400 instead of an undeclared, bodyless response; the
 * reason is stable and the body is never echoed back.
 */
export class MalformedWebhookPayload extends Schema.TaggedError<MalformedWebhookPayload>()(
  "MalformedWebhookPayload",
  {
    reason: Schema.Literals(["invalid-json", "invalid-payload"]),
  },
) {}

/**
 * Failures of the webhook transport itself (authentication and configuration)
 * rather than of the management backend's domain.
 */
export type ManagementWebhookError = WebhookUnauthorized | WebhookNotConfigured;

/** Every error a management backend method can surface. */
export type ManagementError =
  | ManagementNotSupported
  | UnknownDevice
  | InternalServerError
  | ManagementWebhookError;

/**
 * An Apple device event additionally parses its own body in the HTTP layer, so
 * it can surface a declared 400 for input no other endpoint has to decode.
 */
export type AppleDeviceEventError = ManagementError | MalformedWebhookPayload;

/** Every error an Apple management check-in can surface. */
export type AppleCheckinError = ManagementError | ServerInitiatedUnenrollment;

export class MdmOrigin extends Schema.Class<MdmOrigin>("MdmOrigin")({
  url: Schema.String,
}) {
  assetUrl(identifier: string): string {
    return `${this.url}/mdm/apple/assets/${identifier}`;
  }
}

export const CheckinScope = Schema.Union([
  Schema.TaggedStruct("device", {
    udid: Schema.String,
    identityCertificate: Schema.optional(Schema.String),
    /**
     * SHA-256 of the CMS signer certificate, set only after the request
     * signature has been verified. Backends use it to bind a UDID to the
     * identity certificate that first enrolled it.
     */
    identityCertificateFingerprintSha256: Schema.optional(Schema.String),
    /**
     * Serial number (lowercase hex) of the mTLS identity certificate presented
     * by the device. Backends use it to bind the SCEP certificate issued at
     * enrollment to this device, enabling per-device revocation and health.
     */
    identityCertificateSerial: Schema.optional(Schema.String),
    /**
     * Verified client address for the audit log, computed by the HTTP layer
     * with the deployment's trusted-proxy policy. Never taken from a device
     * payload and never echoed back to the device.
     */
    ...AuditContext.fields,
    mdmOrigin: MdmOrigin,
  }),
  Schema.TaggedStruct("user", {
    udid: Schema.String,
    identityCertificate: Schema.optional(Schema.String),
    identityCertificateFingerprintSha256: Schema.optional(Schema.String),
    identityCertificateSerial: Schema.optional(Schema.String),
    ...AuditContext.fields,
    userId: Schema.String,
    userShortName: Schema.optional(Schema.String),
    /**
     * Which connection the user identity came from. `user-channel` is the
     * macOS/Shared iPad user channel (`UserID`), which is only trusted after
     * `UserAuthenticate`. `user-enrollment` is Apple User Enrollment's user
     * channel (`EnrollmentUserID`), where the enrollment itself is the user.
     */
    source: Schema.Literals(["user-channel", "user-enrollment"]),
    /** The per-enrollment identifier Apple sends for a user enrollment. */
    enrollmentId: Schema.optional(Schema.String),
    mdmOrigin: MdmOrigin,
  }),
]);

export type CheckinScope = typeof CheckinScope.Type;

export const AppleDeviceEvent = Schema.Union([
  Schema.TaggedStruct("Authenticate", {
    serialNumber: Schema.optional(Schema.String),
    model: Schema.optional(Schema.String),
    osVersion: Schema.optional(Schema.String),
    /** Present for an Apple User Enrollment, which has no UDID. */
    enrollmentId: Schema.optional(Schema.String),
    /**
     * `user` is Apple User Enrollment (BYOD): one user is enrolled, no device
     * identity is available, and the accessible command/payload set is smaller.
     */
    enrollmentMode: Schema.Literals(["device", "user"]),
    /**
     * Set when the enrolling device is an Apple Watch whose pairing token was
     * verified. The watch is linked to the phone that requested the token.
     */
    watchPairing: Schema.optional(
      Schema.Struct({
        phoneUdid: Schema.String,
        watchUdid: Schema.String,
      }),
    ),
  }),
  /**
   * macOS opens a user-channel session with a two-transaction handshake. The
   * backend validates the device/user binding and records it; the protocol
   * layer answers with a DigestChallenge (or 410 when the user is not managed).
   */
  Schema.TaggedStruct("UserAuthenticate", {}),
  Schema.TaggedStruct("TokenUpdate", {
    pushToken: Schema.String,
    pushMagic: Schema.String,
    topic: Schema.String,
    channel: Schema.Literals(["user", "device"]),
    userId: Schema.optional(Schema.String),
    unlockToken: Schema.optional(Schema.String),
    enrollmentId: Schema.optional(Schema.String),
    awaitingConfiguration: Schema.optional(Schema.Boolean),
    userShortName: Schema.optional(Schema.String),
    userLongName: Schema.optional(Schema.String),
  }),
  Schema.TaggedStruct("CheckOut", { userId: Schema.optional(Schema.String) }),
  Schema.TaggedStruct("BootstrapToken", { token: Schema.String }),
  Schema.TaggedStruct("CommandResult", {
    commandUUID: Schema.String,
    status: Schema.String,
    errorDetail: Schema.optional(Schema.String),
    queryResponses: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
  }),
  Schema.TaggedStruct("DeclarationStatus", {
    statusItems: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
    errors: Schema.optional(
      Schema.Array(
        Schema.Struct({
          statusItem: Schema.optional(Schema.String),
          reasons: Schema.optional(
            Schema.Array(
              Schema.Struct({
                code: Schema.optional(Schema.String),
                description: Schema.optional(Schema.String),
                details: Schema.optional(Schema.Unknown),
              }),
            ),
          ),
        }),
      ),
    ),
  }),
  /**
   * An iPhone asked for an Apple Watch pairing token
   * (`com.apple.watch.pairing`). The backend confirms the phone is enrolled
   * and returns the signed token as `pairingToken`.
   */
  Schema.TaggedStruct("WatchPairing", {
    phoneUdid: Schema.String,
    watchUdid: Schema.String,
    securityToken: Schema.String,
  }),
]);

export type AppleDeviceEvent = typeof AppleDeviceEvent.Type;

/**
 * Optional payload returned by an Apple device event.
 *
 * `Authenticate` may carry a signed Automated Device Enrollment profile so a
 * device enrolling from Setup Assistant receives its tenant profile from the
 * check-in instead of having to install it from the signed URL. The value is
 * base64 because the same result crosses the management webhook boundary.
 * Devices that are not ADE, or that are already managed, return no result.
 */
export const AppleDeviceEventResult = Schema.Struct({
  /** CMS-signed Apple enrollment profile, base64 encoded. */
  enrollmentProfile: Schema.optional(Schema.String),
  /**
   * Signed Apple Watch pairing token, returned for a `WatchPairing` event and
   * handed to the watch through the phone.
   */
  pairingToken: Schema.optional(Schema.String),
});

export type AppleDeviceEventResult = typeof AppleDeviceEventResult.Type;

// Mutually exclusive: what the device should do after a checkin.
// DdmSync and Command cannot both apply at once due to the underlying protocol.
export const ManagementManifest = Schema.Union([
  Schema.TaggedStruct("Idle", {}),
  Schema.TaggedStruct("Command", {
    commandUUID: Schema.String,
    requestType: Schema.String,
    payload: Schema.Unknown,
  }),
  Schema.TaggedStruct("DdmSync", {
    serverToken: Schema.String,
  }),
]);

export type ManagementManifest = typeof ManagementManifest.Type;

export const DdmTokens = Schema.Struct({
  activationsToken: Schema.String,
  configurationsToken: Schema.String,
  assetsToken: Schema.String,
  managementToken: Schema.String,
  /** Combined token that equals the DdmSync server token. */
  declarationsToken: Schema.String,
});

export type DdmTokens = typeof DdmTokens.Type;

export const DdmDeclarationItem = Schema.Struct({
  identifier: Schema.String,
  serverToken: Schema.String,
});

export type DdmDeclarationItem = typeof DdmDeclarationItem.Type;

export const DdmDeclarationItems = Schema.Struct({
  activations: Schema.Array(DdmDeclarationItem),
  configurations: Schema.Array(DdmDeclarationItem),
  assets: Schema.Array(DdmDeclarationItem),
  management: Schema.Array(DdmDeclarationItem),
});

export type DdmDeclarationItems = typeof DdmDeclarationItems.Type;

/**
 * The configuration the server returns for a `ReturnToService` check-in.
 *
 * The Wi-Fi profile is a complete `.mobileconfig`; Apple installs it after the
 * erase so the device can reach the MDM server. The bootstrap token is the raw
 * escrowed bytes (Apple's `BootstrapToken` is a `<data>` value). The device
 * fetches its ADE enrollment profile from Apple when `enabled` is true, so no
 * `MDMProfileData` is included here.
 */
export const AppleReturnToServiceConfiguration = Schema.Struct({
  enabled: Schema.Boolean,
  wifiProfileData: Schema.optional(Schema.Uint8Array),
  bootstrapToken: Schema.optional(Schema.Uint8Array),
  /** Why return to service is unavailable; diagnostics only, never sent. */
  reason: Schema.optional(Schema.String),
});

export type AppleReturnToServiceConfiguration = typeof AppleReturnToServiceConfiguration.Type;

export const WindowsDiscoveryRequest = Schema.Struct({
  emailAddress: Schema.optional(Schema.String),
  requestVersion: Schema.String,
  deviceType: Schema.String,
  applicationVersion: Schema.String,
  osEdition: Schema.Number,
  authPolicies: Schema.Array(Schema.String),
  mdmOrigin: MdmOrigin,
  /**
   * HMAC-signed tenant enrollment token from the discovery URL
   * (`/mdm/windows/discovery?tenant=<token>`). Discovery has no other tenant
   * identity, so this is how a request is routed to the right organization.
   */
  tenantToken: Schema.optional(Schema.String),
  ...AuditContext.fields,
});

export type WindowsDiscoveryRequest = typeof WindowsDiscoveryRequest.Type;

export const WindowsDiscoveryResponse = Schema.Struct({
  authPolicy: Schema.String,
  enrollmentVersion: Schema.String,
  enrollmentPolicyServiceUrl: Schema.String,
  enrollmentServiceUrl: Schema.String,
  authServiceUrl: Schema.optional(Schema.String),
});

export type WindowsDiscoveryResponse = typeof WindowsDiscoveryResponse.Type;

export const WindowsManagementScope = Schema.Struct({
  deviceId: Schema.String,
  identityCertificate: Schema.optional(Schema.String),
  /** Serial from the verified mTLS handshake, when the edge forwards it. */
  identityCertificateSerial: Schema.optional(Schema.String),
  /** Verified client certificate DER, standard base64, from the trusted edge. */
  identityCertificateDerBase64: Schema.optional(Schema.String),
  /** Tenant token preserved on the management URL, if the device kept it. */
  tenantToken: Schema.optional(Schema.String),
  ...AuditContext.fields,
  mdmOrigin: MdmOrigin,
});

export type WindowsManagementScope = typeof WindowsManagementScope.Type;

export const WindowsEnrollmentPolicy = Schema.Struct({
  minimalKeyLength: Schema.String,
  certificateValidityPeriodSeconds: Schema.String,
  renewalPeriodSeconds: Schema.String,
  authToken: Schema.String,
});

export type WindowsEnrollmentPolicy = typeof WindowsEnrollmentPolicy.Type;

/** Request-scoped tenant identity for the WSTEP policy endpoint. */
export type WindowsEnrollmentContext = AuditContext & {
  readonly tenantToken?: string;
};

export const WindowsEnrollmentRequest = Schema.Struct({
  authToken: Schema.String,
  csr: Schema.String,
  deviceId: Schema.optional(Schema.String),
  deviceName: Schema.optional(Schema.String),
  enrollmentType: Schema.optional(Schema.String),
  context: Schema.Record(Schema.String, Schema.String),
  mdmOrigin: MdmOrigin,
  /** Tenant token from the enrollment URL (or provisioning context). */
  tenantToken: Schema.optional(Schema.String),
  ...AuditContext.fields,
  /** Subject from the edge-verified mTLS handshake, when presented. */
  identityCertificate: Schema.optional(Schema.String),
  /** Serial from the edge-verified mTLS handshake, when presented. */
  identityCertificateSerial: Schema.optional(Schema.String),
  /** Verified client certificate DER, standard base64, from the trusted edge. */
  identityCertificateDerBase64: Schema.optional(Schema.String),
});

export type WindowsEnrollmentRequest = typeof WindowsEnrollmentRequest.Type;

// The Windows wire shapes belong to the protocol package so the codec can be
// used with no backend; the backend consumes the same canonical schemas.
export { WindowsEnrollmentResult };
export {
  WindowsManagementRequest,
  WindowsManagementResponse,
  WindowsSyncMLCommand,
  WindowsSyncMLEntry,
  WindowsSyncMLItem,
  WindowsSyncMLMeta,
  WindowsSyncMLSource,
  WindowsSyncMLTarget,
};

export const WindowsDeviceEvent = Schema.Union([
  Schema.TaggedStruct("Enrolled", { deviceId: Schema.String }),
  Schema.TaggedStruct("ManagementCheckin", { deviceId: Schema.String }),
  Schema.TaggedStruct("CommandResult", {
    deviceId: Schema.String,
    status: Schema.String,
    commandRef: Schema.optional(Schema.String),
  }),
]);

export type WindowsDeviceEvent = typeof WindowsDeviceEvent.Type;

// The failure contract is defined beside the protocol port so the codec and
// the backend cannot disagree about a phase or a recorded report.
export { WindowsFailurePhase, WindowsFailureReport };

/**
 * A failed Apple check-in reported by the protocol layer.
 *
 * Apple has no SOAP-style fault envelope: an unparseable plist, an invalid
 * DDM status report or a signature failure is answered with an empty 400. The
 * handler hands the request context back so the backend can attribute the
 * failure to a tenant (from the identity certificate OU) and record a bounded
 * reason. Attribution is best effort; an unattributable failure is dropped
 * rather than guessed.
 */
export const AppleFailureReport = Schema.Struct({
  /** Stable machine-readable cause, e.g. `invalid_plist`. */
  code: Schema.String,
  /** Bounded, already-redacted reason. */
  message: Schema.String,
  /** Which check-in step failed (`checkin`, `authenticate`, `declaration`…). */
  phase: Schema.optional(Schema.String),
  udid: Schema.optional(Schema.String),
  userId: Schema.optional(Schema.String),
  identityCertificate: Schema.optional(Schema.String),
  identityCertificateFingerprintSha256: Schema.optional(Schema.String),
  identityCertificateSerial: Schema.optional(Schema.String),
  ...AuditContext.fields,
});

export type AppleFailureReport = typeof AppleFailureReport.Type;

export declare namespace ManagementBackend {
  export type Service = {
    // Device lifecycle and protocol events (device-initiated)
    readonly appleDeviceEvent: (
      scope: CheckinScope,
      event: AppleDeviceEvent,
    ) => ManagementBackendEffect<void | AppleDeviceEventResult, AppleDeviceEventError>;
    readonly getAppleBootstrapToken: (
      scope: CheckinScope,
    ) => ManagementBackendEffect<string | null, ManagementError>;
    /**
     * Answer Apple's `ReturnToService` check-in. Apple sends this before erasing
     * an ADE device that is configured for return to service; the response
     * carries the Wi-Fi profile and escrowed bootstrap token the device uses to
     * reconnect and re-enroll.
     */
    readonly appleReturnToServiceConfiguration: (
      scope: CheckinScope,
    ) => ManagementBackendEffect<
      AppleReturnToServiceConfiguration,
      ManagementError
    >;

    // Regular device checkin: returns what the device should do next (imperative)
    readonly appleManagementCheckin: (
      scope: CheckinScope,
    ) => ManagementBackendEffect<ManagementManifest, AppleCheckinError>;

    // DDM sub-endpoint handlers (device-initiated)
    readonly getAppleDeclarationTokens: (
      scope: CheckinScope,
    ) => ManagementBackendEffect<DdmTokens, ManagementError>;
    readonly getAppleDeclarationItems: (
      scope: CheckinScope,
    ) => ManagementBackendEffect<
      DdmDeclarationItems,
      ManagementError
    >;
    readonly getAppleDeclaration: (
      scope: CheckinScope,
      type: string,
      identifier: string,
    ) => ManagementBackendEffect<
      Schema.JsonObject | null,
      ManagementError
    >;
    readonly getAppleAsset: (
      identityCertificate: string | undefined,
      identifier: string,
      token?: string,
    ) => ManagementBackendEffect<
      { content: Uint8Array; contentType: string } | null,
      ManagementError
    >;
    /**
     * Serve the OTA manifest an iPhone/iPad downloads for an uploaded `.ipa`.
     *
     * `InstallApplication` accepts a `ManifestURL`, not an inline manifest, so
     * the catalogue has to host the plist itself. The URL is signed and bound
     * to one enrolled device, exactly like the package asset it points at.
     * Optional so protocol adapters without a database keep working.
     */
    readonly getAppleManifest?: (
      identityCertificate: string | undefined,
      identifier: string,
      token?: string,
    ) => ManagementBackendEffect<
      { content: Uint8Array; contentType: string } | null,
      ManagementError
    >;
    /**
     * Fetch the legacy `.mobileconfig` behind a DDM `com.apple.configuration.legacy`
     * declaration. The device-facing route verifies the signed URL before calling
     * this, so this lookup only resolves policy content.
     */
    readonly getAppleProfile?: (
      policyId: PolicyId,
      kind: string,
      deviceId: DeviceId,
    ) => ManagementBackendEffect<
      { content: Uint8Array; contentType: string } | null,
      ManagementError
    >;

    readonly windowsDiscovery: (
      request: WindowsDiscoveryRequest,
    ) => ManagementBackendEffect<
      WindowsDiscoveryResponse,
      ManagementError
    >;
    readonly getWindowsEnrollmentPolicy: (
      authToken: string,
      context?: WindowsEnrollmentContext,
    ) => ManagementBackendEffect<
      WindowsEnrollmentPolicy,
      ManagementError
    >;
    readonly windowsEnroll: (
      request: WindowsEnrollmentRequest,
    ) => ManagementBackendEffect<
      WindowsEnrollmentResult,
      ManagementError
    >;
    readonly windowsManagementCheckin: (
      scope: WindowsManagementScope,
      request: WindowsManagementRequest,
    ) => ManagementBackendEffect<
      WindowsManagementResponse,
      ManagementError
    >;
    readonly windowsDeviceEvent: (
      scope: WindowsManagementScope,
      event: WindowsDeviceEvent,
    ) => ManagementBackendEffect<void, ManagementError>;
    /**
     * Persist an Apple check-in failure the protocol layer detected (an
     * unparseable payload, a bad signature or an invalid DDM report). Optional
     * so protocol adapters without a database (the compliance harness) keep
     * working; the 400 the device receives is never affected.
     */
    readonly appleRecordFailure?: (report: AppleFailureReport) => ManagementBackendEffect<void>;
    /**
     * Persist a fault that never reached the Windows backend (bad SOAP/SyncML).
     * Optional so protocol adapters without a database (the compliance harness)
     * keep working; the fault response is never affected.
     */
    readonly windowsRecordFailure?: (report: WindowsFailureReport) => ManagementBackendEffect<void>;
  };
}

export class ManagementBackend extends Context.Service<
  ManagementBackend,
  ManagementBackend.Service
>()("ManagementBackend") {}
