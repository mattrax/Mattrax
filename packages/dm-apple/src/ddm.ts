import { Context, Effect, Layer, Schema } from "effect";
import { CheckinScope, ManagementBackend } from "@mattrax/management-backend";
import { MdmError, ddmDeclarationItemsResponse, ddmTokensResponse } from "./schema.js";
import type { DdmDeclarationItemsResponse, DdmTokensResponse } from "./schema.js";

const declarationsTimestamp = () => new Date().toISOString().replace(/\.\d{3}Z$/, "Z");

/**
 * Declarative Device Management endpoints a device reaches through its
 * `DeclarativeManagement` check-in. The caller supplies a resolved check-in
 * scope; this slice never resolves request identity itself.
 */
export class AppleDdm extends Context.Service<AppleDdm, AppleDdm.Service>()(
  "@mattrax/dm-apple/AppleDdm",
) {
  static readonly make = (backend: ManagementBackend.Service): AppleDdm.Service => {
    const toMdmError =
      (message: string) =>
      (cause: unknown): MdmError =>
        cause instanceof MdmError ? cause : new MdmError({ message, cause });

    const handleDeclarativeTokens = (
      scope: CheckinScope,
    ): Effect.Effect<DdmTokensResponse, MdmError> =>
      Effect.gen(function* () {
        const tokens = yield* backend.getAppleDeclarationTokens(scope).pipe(
          Effect.catchTag("UnknownDevice", () =>
            Effect.fail(new MdmError({ message: "Unknown device" })),
          ),
          Effect.mapError(toMdmError("Management backend cannot provide declaration tokens")),
        );

        return ddmTokensResponse(tokens, declarationsTimestamp());
      });

    const handleDeclarationItems = (
      scope: CheckinScope,
    ): Effect.Effect<DdmDeclarationItemsResponse, MdmError> =>
      Effect.gen(function* () {
        const items = yield* backend.getAppleDeclarationItems(scope).pipe(
          Effect.catchTag("UnknownDevice", () =>
            Effect.fail(new MdmError({ message: "Unknown device" })),
          ),
          Effect.mapError(toMdmError("Management backend cannot provide declaration items")),
        );

        const tokens = yield* backend.getAppleDeclarationTokens(scope).pipe(
          Effect.catchTag("UnknownDevice", () =>
            Effect.fail(new MdmError({ message: "Unknown device" })),
          ),
          Effect.mapError(toMdmError("Management backend cannot provide declaration tokens")),
        );

        return ddmDeclarationItemsResponse(items, tokens.declarationsToken);
      });

    const handleDeclaration = (
      scope: CheckinScope,
      type: string,
      identifier: string,
    ): Effect.Effect<Schema.JsonObject, MdmError> =>
      Effect.gen(function* () {
        const decl = yield* backend.getAppleDeclaration(scope, type, identifier).pipe(
          Effect.catchTag("UnknownDevice", () =>
            Effect.fail(new MdmError({ message: "Unknown device" })),
          ),
          Effect.mapError(toMdmError("Management backend cannot fetch declaration")),
        );

        if (!decl)
          return yield* Effect.fail(
            new MdmError({ message: `Declaration ${identifier} not found` }),
          );

        return decl;
      });

    return AppleDdm.of({
      handleDeclarativeTokens,
      handleDeclarationItems,
      handleDeclaration,
    });
  };

  static readonly layer = Layer.effect(
    AppleDdm,
    Effect.gen(function* () {
      const backend = yield* ManagementBackend;

      return AppleDdm.make(backend);
    }),
  );
}

export declare namespace AppleDdm {
  export type Service = {
    readonly handleDeclarativeTokens: (
      scope: CheckinScope,
    ) => Effect.Effect<DdmTokensResponse, MdmError>;
    readonly handleDeclarationItems: (
      scope: CheckinScope,
    ) => Effect.Effect<DdmDeclarationItemsResponse, MdmError>;
    readonly handleDeclaration: (
      scope: CheckinScope,
      type: string,
      identifier: string,
    ) => Effect.Effect<Schema.JsonObject, MdmError>;
  };
}
