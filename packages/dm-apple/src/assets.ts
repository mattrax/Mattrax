import { Context, Effect, Layer } from "effect";
import type { HttpClient } from "effect/http";
import { ManagementBackend } from "@mattrax/management-backend";
import { toMdmError } from "./errors.js";
import { MdmError } from "./schema.js";

/**
 * DDM asset and OTA-manifest delivery.
 *
 * These are the only services the `/mdm/apple/assets` and
 * `/mdm/apple/manifests` routes need, so they can be composed and tested
 * without the check-in queue, signature trust, DDM declarations or profiles.
 */
export class AppleAssets extends Context.Service<AppleAssets, AppleAssets.Service>()(
  "@mattrax/dm-apple/AppleAssets",
) {
  static readonly make = (backend: ManagementBackend.Service): AppleAssets.Service => {
    const handleAsset = (
      identityCertificate: string | undefined,
      identifier: string,
      token?: string,
    ): Effect.Effect<
      { content: Uint8Array; contentType: string } | null,
      MdmError,
      HttpClient.HttpClient
    > =>
      backend.getAppleAsset(identityCertificate, identifier, token).pipe(
        Effect.catchTag("ManagementNotSupported", () => Effect.succeed(null)),
        Effect.catchTag("UnknownDevice", () => Effect.succeed(null)),
        Effect.mapError(toMdmError("Failed to fetch asset")),
      );

    const handleManifest = (
      identityCertificate: string | undefined,
      identifier: string,
      token?: string,
    ): Effect.Effect<
      { content: Uint8Array; contentType: string } | null,
      MdmError,
      HttpClient.HttpClient
    > =>
      Effect.gen(function* () {
        if (!backend.getAppleManifest) return null;

        return yield* backend.getAppleManifest(identityCertificate, identifier, token).pipe(
          Effect.catchTag("ManagementNotSupported", () => Effect.succeed(null)),
          Effect.catchTag("UnknownDevice", () => Effect.succeed(null)),
          Effect.mapError(toMdmError("Failed to fetch manifest")),
        );
      });

    return AppleAssets.of({ handleAsset, handleManifest });
  };

  static readonly layer = Layer.effect(
    AppleAssets,
    Effect.gen(function* () {
      const backend = yield* ManagementBackend;

      return AppleAssets.make(backend);
    }),
  );
}

export declare namespace AppleAssets {
  export type Service = {
    readonly handleAsset: (
      identityCertificate: string | undefined,
      identifier: string,
      token?: string,
    ) => Effect.Effect<
      { content: Uint8Array; contentType: string } | null,
      MdmError,
      HttpClient.HttpClient
    >;
    readonly handleManifest: (
      identityCertificate: string | undefined,
      identifier: string,
      token?: string,
    ) => Effect.Effect<
      { content: Uint8Array; contentType: string } | null,
      MdmError,
      HttpClient.HttpClient
    >;
  };
}
