import { Effect, Layer, Predicate, Schema } from "effect";
import {
  WindowsCheckinError,
  WindowsCheckinPort,
} from "@mattrax/dm-windows/port";
import type {
  WindowsCheckinPortContract,
  WindowsManagementScope,
} from "@mattrax/dm-windows/port";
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
const checkinFailure = (cause: unknown): WindowsCheckinError => {
  if (cause instanceof WindowsCheckinError) return cause;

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
 * channel. `checkin` intentionally records the `ManagementCheckin` device
 * event inside the Windows backend implementation.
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
    backend
      .windowsManagementCheckin(toBackendScope(scope), {
        sessionID: request.sessionID,
        msgID: request.msgID,
        source: request.source,
        target: request.target,
        statuses: [...request.statuses],
        alerts: [...request.alerts],
        results: request.results ? [...request.results] : undefined,
      })
      .pipe(Effect.mapError(checkinFailure)),

  recordFailure: (report) =>
    backend.windowsRecordFailure === undefined
      ? Effect.void
      : backend.windowsRecordFailure(report),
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

/**
 * Provide `WindowsCheckinPort` from whatever `ManagementBackend` the host
 * already assembles. Protocol-only hosts provide the tag directly instead.
 */
export const WindowsCheckinPortFromManagementBackend = Layer.effect(
  WindowsCheckinPort,
  Effect.gen(function* () {
    return makeWindowsCheckinPort(yield* ManagementBackend);
  }),
);
