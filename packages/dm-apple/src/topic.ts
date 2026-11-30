import { Context, Effect, Exit, Layer } from "effect";
import { extractTopicFromCertPemEffect } from "./cert.js";
import type { AppleTopicError } from "./cert.js";
import { AppleMdmConfig } from "./config.js";

const placeholderTopic = "com.apple.mgmt.External.placeholder";

/**
 * Resolve the APNs topic from the configured Apple vendor certificate.
 *
 * A host without a vendor certificate keeps the placeholder topic so protocol
 * handling and tests can run without APNs provisioning.
 */
export class AppleMdmTopic extends Context.Service<AppleMdmTopic, AppleMdmTopic.Service>()(
  "@mattrax/dm-apple/AppleMdmTopic",
) {
  static readonly make = (
    config: AppleMdmConfig.Service,
    extractTopic: (
      pem: string,
    ) => Effect.Effect<string | null, AppleTopicError> = extractTopicFromCertPemEffect,
  ): AppleMdmTopic.Service => {
    let warned = false;

    // Share one extraction across concurrent callers and keep only a success:
    // a transient parse failure is retried on the next check-in instead of
    // being pinned for the life of the service.
    const topic = config.cloudAppleVendorCert
      ? Effect.runSync(
          Effect.cachedWithTTL(extractTopic(config.cloudAppleVendorCert), (exit) =>
            Exit.isSuccess(exit) ? "Infinity" : 0,
          ),
        )
      : undefined;

    const get = Effect.gen(function* () {
      if (!topic) return placeholderTopic;

      // A failed parse degrades to the placeholder topic, like an unreadable
      // certificate; the cache above does not retain that failure.
      const parsed = yield* topic.pipe(
        Effect.catchTag("AppleTopicError", () => Effect.succeed(null)),
      );

      if (!parsed && !warned) {
        warned = true;
        yield* Effect.logWarning(
          "Configured Apple MDM vendor certificate could not supply an APNs topic; using the placeholder topic",
        );
      }

      return parsed ?? placeholderTopic;
    });

    return AppleMdmTopic.of({
      get,
    });
  };

  static readonly layer = Layer.effect(
    AppleMdmTopic,
    Effect.gen(function* () {
      const config = yield* AppleMdmConfig;

      return AppleMdmTopic.make(config);
    }),
  );
}

export declare namespace AppleMdmTopic {
  export type Service = {
    readonly get: Effect.Effect<string>;
  };
}
