import { Context, Effect, Layer, Option } from "effect";
import { MdmError } from "./schema.js";
import { verifyMdmSignatureEffect } from "./signature.js";
import type { VerifiedMdmSignature } from "./signature.js";
import { AppleMdmTrust } from "./trust.js";
import type { AppleMdmTrustService } from "./trust.js";

/**
 * Verify the CMS signature Apple puts on an MDM request.
 *
 * This is deliberately its own slice: the raw route needs it before it can
 * trust any identity header, and a host can compose it without a management
 * backend, check-in queue or DDM services.
 */
export class AppleSignature extends Context.Service<AppleSignature, AppleSignature.Service>()(
  "@mattrax/dm-apple/AppleSignature",
) {
  static readonly make = (options: { readonly trust?: AppleMdmTrustService }): AppleSignature.Service => {
    const trust = options.trust;

    return AppleSignature.of({
      verifyDeviceSignature: (input) =>
        Effect.gen(function* () {
          // Hosts that do not wire trust keep the historical behaviour. Once a
          // host opts in (Cloud), a missing signature or CA is fatal.
          if (!trust) return null;

          if (!input.signature) {
            if (trust.requireSignature)
              return yield* Effect.fail(new MdmError({ message: "Missing Mdm-Signature" }));

            return null;
          }

          // Resolve the tenant's CA from the identity certificate subject (its
          // OU) so one tenant's identity can never be verified (or trusted)
          // against another tenant's CA.
          const caCertPems = yield* trust.caCertPems(input.identityCertificateSubject);

          if (caCertPems.length === 0) {
            if (trust.requireSignature)
              return yield* Effect.fail(
                new MdmError({ message: "No SCEP CA configured to verify Mdm-Signature" }),
              );

            return null;
          }

          return yield* verifyMdmSignatureEffect({
            signature: input.signature!,
            body: input.body,
            caCertPems,
            identityCertificateSubject: input.identityCertificateSubject,
            identityCertificateSerial: input.identityCertificateSerial,
            identityCertificateFingerprintSha256: input.identityCertificateFingerprintSha256,
          }).pipe(
            Effect.mapError(
              (cause) =>
                new MdmError({
                  message: cause.message,
                  // Keep the typed reason on the cause so diagnostics can tell
                  // an expired certificate from a malformed CMS signature.
                  cause,
                }),
            ),
          );
        }),
    });
  };

  static readonly layer = Layer.effect(
    AppleSignature,
    Effect.gen(function* () {
      const trust = yield* Effect.serviceOption(AppleMdmTrust);

      return AppleSignature.make({ trust: Option.getOrUndefined(trust) });
    }),
  );
}

export declare namespace AppleSignature {
  export type Service = {
    readonly verifyDeviceSignature: (input: {
      readonly signature?: string;
      readonly body: ArrayBuffer;
      readonly identityCertificateSubject?: string;
      readonly identityCertificateSerial?: string;
      readonly identityCertificateFingerprintSha256?: string;
    }) => Effect.Effect<VerifiedMdmSignature | null, MdmError>;
  };
}
