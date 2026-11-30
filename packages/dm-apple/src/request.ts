import { Context, Effect, Layer } from "effect";
import { CheckinScope, MdmOrigin } from "@mattrax/management-backend";
import type { resolveCheckinChannel } from "./schema.js";
import { AppleMdmConfig } from "./config.js";

const [DeviceCheckinScope, UserCheckinScope] = CheckinScope.members;

/**
 * Request metadata the protocol layer hands to the backend for the audit log.
 * It is deliberately separate from the device payload: the MDM protocol never
 * sees an address, and a device cannot assert one.
 */
export type RequestAuditContext = {
  readonly clientIp?: string;
  readonly userAgent?: string;
};

/**
 * The identity the deployment boundary verified for one Apple MDM request.
 *
 * The raw headers are untrusted until the CMS signature (when trust is wired)
 * has been checked, so this service is provided once, after verification, and
 * every scope built for the request consumes it from here instead of taking
 * four or five positional optionals.
 */
export class AppleRequestIdentity extends Context.Service<
  AppleRequestIdentity,
  AppleRequestIdentity.Service
>()("@mattrax/dm-apple/AppleRequestIdentity") {
  static readonly make = (
    identity: AppleRequestIdentity.Service,
  ): AppleRequestIdentity.Service => AppleRequestIdentity.of(identity);

  static readonly layer = (
    identity: AppleRequestIdentity.Service,
  ): Layer.Layer<AppleRequestIdentity> =>
    Layer.succeed(AppleRequestIdentity, AppleRequestIdentity.of(identity));
}

export declare namespace AppleRequestIdentity {
  export type Service = {
    readonly identityCertificate?: string;
    /** SHA-256 of the verified CMS signer, when the host verified a signature. */
    readonly identityCertificateFingerprintSha256?: string;
    /** Serial (lowercase hex) of the mTLS identity presented by the device. */
    readonly identityCertificateSerial?: string;
    readonly clientIp?: string;
    readonly userAgent?: string;
  };
}

/**
 * The public origin used to build scope URLs. Kept separate from
 * `AppleMdmConfig` so a route that only builds a scope does not receive the
 * rest of the protocol configuration (vendor key and auth secret).
 */
export class AppleMdmOrigin extends Context.Service<AppleMdmOrigin, MdmOrigin>()(
  "@mattrax/dm-apple/AppleMdmOrigin",
) {
  static readonly make = (origin: string): MdmOrigin =>
    AppleMdmOrigin.of(new MdmOrigin({ url: origin }));

  static readonly layer = Layer.effect(
    AppleMdmOrigin,
    Effect.map(AppleMdmConfig, (config) => AppleMdmOrigin.make(config.origin)),
  );
}

/**
 * Build the check-in scope for a resolved device/user channel.
 *
 * The identity certificate fields are identical on both channels: a user
 * connection is still authenticated by the device's mTLS identity and never by
 * a user password. The request identity is resolved once at the HTTP boundary
 * and read from context here, so the route and the service share the same scope
 * a command result is attributed to.
 */
export const appleCheckinScope = (
  channel: NonNullable<ReturnType<typeof resolveCheckinChannel>>,
): Effect.Effect<CheckinScope, never, AppleRequestIdentity | AppleMdmOrigin> =>
  Effect.gen(function* () {
    const identity = yield* AppleRequestIdentity;
    const mdmOrigin = yield* AppleMdmOrigin;

    const scopeIdentity = {
      identityCertificate: identity.identityCertificate,
      identityCertificateFingerprintSha256: identity.identityCertificateFingerprintSha256,
      identityCertificateSerial: identity.identityCertificateSerial,
      clientIp: identity.clientIp,
      userAgent: identity.userAgent,
      mdmOrigin,
    };

    if (channel.kind === "device")
      return DeviceCheckinScope.make({
        udid: channel.deviceIdentifier,
        ...scopeIdentity,
      });

    return UserCheckinScope.make({
      udid: channel.deviceIdentifier,
      enrollmentId: channel.enrollmentId,
      source: channel.source,
      userId: channel.userId,
      userShortName: channel.userShortName,
      ...scopeIdentity,
    });
  });
