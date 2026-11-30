import { Context, Data, Effect, Schema } from "effect";
import type { HttpClient } from "effect/http";
import type {
  WindowsManagementRequest,
  WindowsManagementResponse,
} from "./syncmlSchema.js";

export type {
  WindowsManagementRequest,
  WindowsManagementResponse,
  WindowsSyncMLCommand,
  WindowsSyncMLEntry,
  WindowsSyncMLItem,
  WindowsSyncMLMeta,
  WindowsSyncMLSource,
  WindowsSyncMLTarget,
} from "./syncmlSchema.js";

/** Where in the Windows protocol a failed request stopped. */
export const WindowsFailurePhase = Schema.Literals([
  "discovery",
  "wstep",
  "enrollment",
  "policy",
  "command",
]);

export type WindowsFailurePhase = typeof WindowsFailurePhase.Type;

/** The MDM origin advertised to a Windows device. */
export type WindowsMdmOrigin = {
  readonly url: string;
};

/**
 * Request-scoped identity the HTTP layer forwards from URL/headers.
 *
 * The tenant token travels in `?tenant=`; the identity fields come from the
 * verified mTLS handshake. Nothing here is part of the SyncML body.
 */
export type WindowsCheckinContext = {
  readonly tenantToken?: string;
  readonly identityCertificate?: string;
  readonly identityCertificateSerial?: string;
  /** Verified client certificate DER as standard base64. */
  readonly identityCertificateDerBase64?: string;
  /** Verified client address, set by the deployment boundary for the audit log. */
  readonly clientIp?: string;
  /** Bounded request `User-Agent`; audit only. */
  readonly userAgent?: string;
};

// ---------------------------------------------------------------------------
// Discovery (MS-MDE)
// ---------------------------------------------------------------------------

export type WindowsDiscoveryRequest = {
  readonly emailAddress?: string;
  readonly requestVersion: string;
  readonly deviceType: string;
  readonly applicationVersion: string;
  readonly osEdition: number;
  readonly authPolicies: ReadonlyArray<string>;
  readonly mdmOrigin: WindowsMdmOrigin;
} & Pick<WindowsCheckinContext, "tenantToken" | "clientIp" | "userAgent">;

export type WindowsDiscoveryResult = {
  readonly authPolicy: string;
  readonly enrollmentVersion: string;
  readonly enrollmentPolicyServiceUrl: string;
  readonly enrollmentServiceUrl: string;
  readonly authServiceUrl?: string;
};

// ---------------------------------------------------------------------------
// Policy (MS-XCEP)
// ---------------------------------------------------------------------------

export type WindowsPolicyRequest = {
  readonly authToken: string;
} & Pick<WindowsCheckinContext, "tenantToken" | "clientIp" | "userAgent">;

export type WindowsEnrollmentPolicy = {
  readonly minimalKeyLength: string;
  readonly certificateValidityPeriodSeconds: string;
  readonly renewalPeriodSeconds: string;
  readonly authToken: string;
};

// ---------------------------------------------------------------------------
// Enrollment (MS-WSTEP)
// ---------------------------------------------------------------------------

export type WindowsEnrollmentRequest = {
  readonly authToken: string;
  readonly csr: string;
  readonly deviceId?: string;
  readonly deviceName?: string;
  readonly enrollmentType?: string;
  readonly context: Readonly<Record<string, string>>;
  readonly mdmOrigin: WindowsMdmOrigin;
} & WindowsCheckinContext;

export const WindowsEnrollmentResult = Schema.Struct({
  deviceId: Schema.String,
  signedCertificate: Schema.String,
  identityCertificate: Schema.String,
  username: Schema.String,
  secret: Schema.String,
  providerId: Schema.String,
});

export type WindowsEnrollmentResult = typeof WindowsEnrollmentResult.Type;

// ---------------------------------------------------------------------------
// Management check-in (OMA-DM / SyncML)
// ---------------------------------------------------------------------------

export type WindowsManagementScope = {
  readonly deviceId: string;
  readonly mdmOrigin: WindowsMdmOrigin;
} & WindowsCheckinContext;

export type WindowsManagementCheckin = {
  readonly scope: WindowsManagementScope;
  readonly request: WindowsManagementRequest;
};

// ---------------------------------------------------------------------------
// Fault reporting
// ---------------------------------------------------------------------------

/**
 * A protocol-level Windows fault reported by the SOAP/SyncML layer.
 *
 * Those failures happen above the management backend, so the port receives
 * the request context for tenant/device attribution. Recording the report
 * must never change the SOAP fault returned to the device.
 */
export const WindowsFailureReport = Schema.Struct({
  phase: WindowsFailurePhase,
  /** Stable machine-readable cause, e.g. `missing_token`. */
  code: Schema.String,
  /** Curated, already-redacted reason; the recorder bounds it again. */
  message: Schema.String,
  detail: Schema.optional(Schema.String),
  tenantToken: Schema.optional(Schema.String),
  identityCertificate: Schema.optional(Schema.String),
  identityCertificateSerial: Schema.optional(Schema.String),
  /** Windows `DeviceID` the request asserted, when it got that far. */
  deviceId: Schema.optional(Schema.String),
  /** Verified client address for the audit log. */
  clientIp: Schema.optional(Schema.String),
  /** Bounded request `User-Agent` (audit only). */
  userAgent: Schema.optional(Schema.String),
});

export type WindowsFailureReport = typeof WindowsFailureReport.Type;

/**
 * Why a check-in failed, reduced to the decisions the protocol makes.
 *
 * The protocol only needs to know whether to give the operator the
 * enrollment-link recovery message, whether the failure was already written
 * to the durable history, and whether it was an internal server fault.
 */
export type WindowsCheckinFailureKind = "unknown_device" | "internal_error" | "other";

export class WindowsCheckinError extends Data.TaggedError("WindowsCheckinError")<{
  readonly kind: WindowsCheckinFailureKind;
  /** The backend already wrote this failure to its durable history. */
  readonly recorded?: boolean;
  readonly cause?: unknown;
}> {}

/**
 * The narrow backend surface the Windows protocol needs.
 *
 * It is deliberately not `ManagementBackend`: parsing a SOAP envelope must
 * not require the Apple check-in graph (or any database at all). A caller that
 * only wants the wire codec can provide a small in-memory implementation.
 *
 * `checkin` owns every persistence decision. The protocol only encodes the
 * returned commands. Implementations also own device authentication; the
 * protocol trusts the request context the host supplies, so mount the routes
 * only with an authenticated adapter (Cloud does).
 */
export interface WindowsCheckinPortContract {
  readonly discovery: (
    request: WindowsDiscoveryRequest,
  ) => Effect.Effect<WindowsDiscoveryResult, WindowsCheckinError, HttpClient.HttpClient>;
  readonly policy: (
    request: WindowsPolicyRequest,
  ) => Effect.Effect<
    WindowsEnrollmentPolicy,
    WindowsCheckinError,
    HttpClient.HttpClient
  >;
  readonly enroll: (
    request: WindowsEnrollmentRequest,
  ) => Effect.Effect<WindowsEnrollmentResult, WindowsCheckinError, HttpClient.HttpClient>;
  readonly checkin: (
    checkin: WindowsManagementCheckin,
  ) => Effect.Effect<WindowsManagementResponse, WindowsCheckinError, HttpClient.HttpClient>;
  /**
   * Persist a fault that never reached the backend. Optional so a protocol
   * adapter without persistence keeps working; the fault response is never
   * affected.
   */
  readonly recordFailure?: (
    report: WindowsFailureReport,
  ) => Effect.Effect<void, never, HttpClient.HttpClient>;
}

export class WindowsCheckinPort extends Context.Service<
  WindowsCheckinPort,
  WindowsCheckinPortContract
>()("WindowsCheckinPort") {}

export declare namespace WindowsCheckinPort {
  export type Service = WindowsCheckinPortContract;
}
