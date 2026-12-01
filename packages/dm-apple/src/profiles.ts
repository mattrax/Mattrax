import { DeviceId, PolicyId } from "@mattrax/crypto";
import { Context, Effect, Layer, Schema } from "effect";
import type { HttpClient } from "effect/http";
import { ManagementBackend } from "@mattrax/management-backend";
import { PlistValue, serializePlist } from "@mattrax/plist";
import { AppleMdmConfig } from "./config.js";
import { buildAppleEnrollmentProfile } from "./enrollment.js";
import { toMdmError } from "./errors.js";
import { MdmError } from "./schema.js";
import { AppleMdmTopic } from "./topic.js";
import { verifyAppleProfileTokenEffect } from "./tokens.js";

/**
 * Serve the legacy `.mobileconfig` behind a signed DDM profile URL.
 *
 * The URL is authenticated by its signature, not the MDM check-in identity
 * certificate, which keeps this separate from `AppleCheckin`.
 */
export class AppleProfiles extends Context.Service<AppleProfiles, AppleProfiles.Service>()(
  "@mattrax/dm-apple/AppleProfiles",
) {
  static readonly make = (
    backend: ManagementBackend.Service,
    config: AppleMdmConfig.Service,
  ): AppleProfiles.Service => {
    const profileSecret = (): string | undefined => config.authSecret;

    const handleProfile = (
      deviceToken: string,
      policyId: string,
      kind: string,
      token: string | undefined,
      deviceId: string | undefined,
      expiresAt: number | undefined,
    ): Effect.Effect<
      { content: Uint8Array; contentType: string } | null,
      MdmError,
      HttpClient.HttpClient
    > =>
      Effect.gen(function* () {
        const secret = profileSecret();

        // DDM profile fetches are unauthenticated at the transport level, so a
        // valid signature is mandatory. Fail closed when the host has not
        // configured a secret.
        if (!secret || !token || !deviceId || expiresAt === undefined) return null;

        if (!Number.isSafeInteger(expiresAt) || expiresAt <= Math.floor(Date.now() / 1000))
          return null;

        // The device id and expiry are in the signed message, not trusted from
        // the URL alone. A leaked link stops working and cannot be re-pointed.
        const valid = yield* verifyAppleProfileTokenEffect(secret, token, {
          policyId,
          kind,
          deviceToken,
          deviceId,
          expiresAt,
        }).pipe(
          Effect.mapError(
            (cause) => new MdmError({ message: "Failed to verify profile token", cause }),
          ),
        );

        if (!valid) return null;

        if (!backend.getAppleProfile) return null;

        return yield* backend
          .getAppleProfile(
            PolicyId.fromParam(policyId),
            kind,
            DeviceId.fromParam(deviceId),
          )
          .pipe(
          Effect.catchTag("ManagementNotSupported", () => Effect.succeed(null)),
          Effect.catchTag("UnknownDevice", () => Effect.succeed(null)),
          Effect.mapError(toMdmError("Failed to fetch profile")),
        );
      });

    return AppleProfiles.of({ handleProfile });
  };

  static readonly layer = Layer.effect(
    AppleProfiles,
    Effect.gen(function* () {
      const backend = yield* ManagementBackend;
      const config = yield* AppleMdmConfig;

      return AppleProfiles.make(backend, config);
    }),
  );
}

export declare namespace AppleProfiles {
  export type Service = {
    readonly handleProfile: (
      deviceToken: string,
      policyId: string,
      kind: string,
      token: string | undefined,
      deviceId: string | undefined,
      expiresAt: number | undefined,
    ) => Effect.Effect<
      { content: Uint8Array; contentType: string } | null,
      MdmError,
      HttpClient.HttpClient
    >;
  };
}

/**
 * Build the `.mobileconfig` a device receives from the enrollment flow.
 * It needs configuration and the APNs topic, but no management backend.
 */
export class AppleEnrollmentProfiles extends Context.Service<
  AppleEnrollmentProfiles,
  AppleEnrollmentProfiles.Service
>()("@mattrax/dm-apple/AppleEnrollmentProfiles") {
  static readonly make = (
    config: AppleMdmConfig.Service,
    topic: string,
  ): AppleEnrollmentProfiles.Service => {
    const generateEnrollmentProfile = (options?: {
      readonly challenge?: string;
      readonly organizationId?: string;
      readonly organizationName?: string;
      readonly supportEmail?: string;
      readonly displayName?: string;
      readonly identifier?: string;
      /** Issue an Apple User Enrollment (BYOD) profile for this Managed Apple Account. */
      readonly managedAppleAccount?: string;
      /** Advertise Apple Watch pairing tokens for a tenant that supports them. */
      readonly watchEnrollment?: boolean;
    }): Effect.Effect<string, MdmError> =>
      serializePlist(
        Schema.decodeUnknownSync(PlistValue)(
          buildAppleEnrollmentProfile({
            origin: config.origin,
            topic,
            organizationId: options?.organizationId ?? config.organizationId ?? "",
            organizationName: options?.organizationName ?? config.organizationName ?? "Mattrax",
            supportEmail: options?.supportEmail ?? config.supportEmail,
            challenge: options?.challenge ?? crypto.randomUUID(),
            displayName: options?.displayName,
            identifier: options?.identifier,
            watchEnrollment: options?.watchEnrollment,
            userEnrollment: options?.managedAppleAccount
              ? { managedAppleAccount: options.managedAppleAccount }
              : undefined,
          }),
        ),
      ).pipe(
        Effect.mapError(
          (cause) => new MdmError({ message: "Failed to serialize enrollment profile", cause }),
        ),
      );

    return AppleEnrollmentProfiles.of({ generateEnrollmentProfile });
  };

  static readonly layer = Layer.effect(
    AppleEnrollmentProfiles,
    Effect.gen(function* () {
      const config = yield* AppleMdmConfig;
      const topic = yield* AppleMdmTopic;

      return AppleEnrollmentProfiles.make(config, yield* topic.get);
    }),
  );
}

export declare namespace AppleEnrollmentProfiles {
  export type Service = {
    readonly generateEnrollmentProfile: (options?: {
      readonly challenge?: string;
      readonly organizationId?: string;
      readonly organizationName?: string;
      readonly supportEmail?: string;
      readonly displayName?: string;
      readonly identifier?: string;
      /** Issue an Apple User Enrollment (BYOD) profile for this Managed Apple Account. */
      readonly managedAppleAccount?: string;
      /** Advertise Apple Watch pairing tokens for a tenant that supports them. */
      readonly watchEnrollment?: boolean;
    }) => Effect.Effect<string, MdmError>;
  };
}
