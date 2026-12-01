import { Cause, Effect, Layer, Predicate, Schema } from "effect";
import { WindowsCheckinError, WindowsCheckinPort } from "@mattrax/dm-windows/port";
import type {
  WindowsCheckinPortContract,
  WindowsDiscoveryResult as ProtocolWindowsDiscoveryResult,
  WindowsEnrollmentPolicy as ProtocolWindowsEnrollmentPolicy,
  WindowsFailureReport as ProtocolWindowsFailureReport,
  WindowsManagementScope,
} from "@mattrax/dm-windows/port";
import type {
  WindowsManagementRequest as ProtocolWindowsManagementRequest,
  WindowsManagementResponse as ProtocolWindowsManagementResponse,
} from "@mattrax/dm-windows/syncml-schema";
import type {
  WindowsDiscoveryResponse,
  WindowsEnrollmentPolicy as BackendWindowsEnrollmentPolicy,
  WindowsFailureReport,
  WindowsManagementRequest as BackendWindowsManagementRequest,
  WindowsManagementResponse as BackendWindowsManagementResponse,
} from "./index.js";
import { ManagementBackend, MdmOrigin } from "./index.js";

const recorded = (cause: unknown): boolean =>
  Schema.is(Schema.Struct({ recorded: Schema.optional(Schema.Boolean) }))(cause) &&
  cause.recorded === true;

/**
 * Reduce a backend failure to the decisions the protocol makes.
 *
 * The protocol does not import backend error types: it only needs the
 * enrollment-link recovery case, the internal-server code and whether the
 * failure is already in the durable history.
 */
const protocolError = (cause: unknown): WindowsCheckinError | undefined =>
  Predicate.isTagged(cause, "WindowsCheckinError") ? (cause as WindowsCheckinError) : undefined;

const checkinFailure = (cause: unknown): WindowsCheckinError => {
  const existing = protocolError(cause);

  if (existing) return existing;

  if (Predicate.isTagged(cause, "UnknownDevice"))
    return new WindowsCheckinError({
      kind: "unknown_device",
      recorded: recorded(cause),
      cause,
    });

  if (Predicate.isTagged(cause, "InternalServerError"))
    return new WindowsCheckinError({
      kind: "internal_error",
      recorded: recorded(cause),
      cause,
    });

  return new WindowsCheckinError({ kind: "other", cause });
};

const mdmOrigin = (origin: { readonly url: string }) => new MdmOrigin({ url: origin.url });

/**
 * Implement the protocol port with the full management backend.
 *
 * Every persistence decision stays inside `ManagementBackend`; this adapter
 * only translates the protocol-local request shapes and narrows the error
 * channel. `checkin` emits the `ManagementCheckin` device event after a
 * successful check-in, so every backend (including the HTTP adapter, which
 * publishes it as a webhook) receives it exactly as the protocol used to.
 *
 * The Windows backend's check-in already refreshes liveness, and the event
 * touches it again. That duplicate predates the port; it is preserved here
 * rather than changing externally visible check-in semantics.
 */
export const makeWindowsCheckinPort = (
  backend: ManagementBackend.Service,
): WindowsCheckinPortContract => ({
  discovery: (request) =>
    backend
      .windowsDiscovery({
        emailAddress: request.emailAddress,
        requestVersion: request.requestVersion,
        deviceType: request.deviceType,
        applicationVersion: request.applicationVersion,
        osEdition: request.osEdition,
        authPolicies: [...request.authPolicies],
        mdmOrigin: mdmOrigin(request.mdmOrigin),
        tenantToken: request.tenantToken,
        clientIp: request.clientIp,
        userAgent: request.userAgent,
      })
      .pipe(Effect.mapError(checkinFailure)),

  policy: (request) =>
    backend
      .getWindowsEnrollmentPolicy(request.authToken, {
        tenantToken: request.tenantToken,
        clientIp: request.clientIp,
        userAgent: request.userAgent,
      })
      .pipe(Effect.mapError(checkinFailure)),

  enroll: (request) =>
    backend
      .windowsEnroll({
        authToken: request.authToken,
        csr: request.csr,
        deviceId: request.deviceId,
        deviceName: request.deviceName,
        enrollmentType: request.enrollmentType,
        context: { ...request.context },
        mdmOrigin: mdmOrigin(request.mdmOrigin),
        tenantToken: request.tenantToken,
        clientIp: request.clientIp,
        userAgent: request.userAgent,
        identityCertificate: request.identityCertificate,
        identityCertificateSerial: request.identityCertificateSerial,
        identityCertificateDerBase64: request.identityCertificateDerBase64,
      })
      .pipe(Effect.mapError(checkinFailure)),

  checkin: ({ scope, request }) =>
    Effect.gen(function* () {
      const backendScope = toBackendScope(scope);
      const response = yield* backend
        .windowsManagementCheckin(backendScope, {
          sessionID: request.sessionID,
          msgID: request.msgID,
          source: request.source,
          target: request.target,
          statuses: [...request.statuses],
          alerts: [...request.alerts],
          results: request.results ? [...request.results] : undefined,
        })
        .pipe(Effect.mapError(checkinFailure));

      // The check-in is an acknowledgement, and some backends (notably the
      // HTTP adapter) publish it as their own webhook. Emit it here, after the
      // check-in succeeded, so every ManagementBackend receives it exactly as
      // the protocol used to. A failure never changes the SyncML status. This
      // also touches liveness again, matching the protocol's old duplicate.
      yield* backend
        .windowsDeviceEvent(backendScope, {
          _tag: "ManagementCheckin",
          deviceId: scope.deviceId,
        })
        .pipe(
          Effect.catchCause((cause) =>
            Cause.hasInterrupts(cause)
              ? Effect.failCause(
                  Cause.fromReasons<never>(cause.reasons.filter(Cause.isInterruptReason)),
                )
              : Effect.logWarning(
                  `Windows device event failed for ${scope.deviceId}: ${String(cause)}`,
                ),
          ),
        );

      return response;
    }),

  recordFailure: (report) =>
    backend.windowsRecordFailure === undefined ? Effect.void : backend.windowsRecordFailure(report),
});

const toBackendScope = (scope: WindowsManagementScope) => ({
  deviceId: scope.deviceId,
  identityCertificate: scope.identityCertificate,
  identityCertificateSerial: scope.identityCertificateSerial,
  identityCertificateDerBase64: scope.identityCertificateDerBase64,
  tenantToken: scope.tenantToken,
  clientIp: scope.clientIp,
  userAgent: scope.userAgent,
  mdmOrigin: mdmOrigin(scope.mdmOrigin),
});

type Equal<Left, Right> =
  (<Value>() => Value extends Left ? 1 : 2) extends <Value>() => Value extends Right ? 1 : 2
    ? true
    : false;

type Assert<Value extends true> = Value;

/**
 * The adapter is the compatibility boundary: if either side's DTO changes,
 * this file stops compiling instead of the protocol and backend drifting.
 */
export type WindowsCheckinPortTypesMatchBackend = [
  Assert<Equal<ProtocolWindowsDiscoveryResult, WindowsDiscoveryResponse>>,
  Assert<Equal<ProtocolWindowsEnrollmentPolicy, BackendWindowsEnrollmentPolicy>>,
  Assert<Equal<ProtocolWindowsFailureReport, WindowsFailureReport>>,
  Assert<Equal<ProtocolWindowsManagementRequest, BackendWindowsManagementRequest>>,
  Assert<Equal<ProtocolWindowsManagementResponse, BackendWindowsManagementResponse>>,
];

/**
 * Provide `WindowsCheckinPort` from whatever `ManagementBackend` the host
 * already assembles. Protocol-only hosts provide the tag directly instead.
 *
 * The adapter is also the authentication boundary: it forwards the verified
 * identity from the request context only. Mount the protocol routes with an
 * authenticated adapter (as Cloud does); a bare fake port must authenticate
 * its own callers.
 */
export const WindowsCheckinPortFromManagementBackend = Layer.effect(
  WindowsCheckinPort,
  Effect.gen(function* () {
    return makeWindowsCheckinPort(yield* ManagementBackend);
  }),
);
