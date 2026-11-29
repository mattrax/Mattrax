import { openWithPassphrase } from "@mattrax/crypto";
import type { PassphraseEnvelope } from "@mattrax/crypto";
import {
  CUTOVER_FORMAT,
  CutoverArchiveError,
  decodeCutoverArchive,
} from "@mattrax/enterprise-domain";
import type { CutoverEnvelope, CutoverPayload } from "@mattrax/enterprise-domain";
import { Effect } from "effect";
import { BadPassphrase, MalformedArchive } from "./failure.ts";

/**
 * A decrypted file. The CLI accepts both encrypted formats Mattrax writes:
 *
 * - `mattrax.cutover`: a schema-validated tenant snapshot with a manifest and
 *   two digests (see `packages/enterprise-domain/src/Cutover.ts`).
 * - a device handover envelope: a smaller, self-describing PBKDF2/AES-GCM
 *   object whose payload is the device-disposal document.
 *
 * They stay separate on purpose: the cutover payload is a typed tenant export
 * that the import path must validate, while handover is a one-file disposal
 * record that has no import path. Both use PBKDF2-HMAC-SHA256 with 600,000
 * iterations and AES-256-GCM.
 */
export type DecodedMattraxArchive =
  | {
      readonly kind: "handover";
      readonly document: unknown;
    }
  | {
      readonly kind: "cutover";
      readonly envelope: CutoverEnvelope;
      readonly payload: CutoverPayload;
    };

const isCutoverEnvelope = (value: unknown): value is { readonly format: string } =>
  typeof value === "object" &&
  value !== null &&
  "format" in value &&
  (value as { readonly format?: unknown }).format === CUTOVER_FORMAT;

/**
 * The one failure `@mattrax/crypto` reports when AES-GCM authentication
 * rejects the key. Everything else it throws is a malformed envelope.
 */
const WRONG_PASSPHRASE_MESSAGE = "The passphrase is incorrect or the archive has been modified";

const malformed = (message: string): MalformedArchive => new MalformedArchive({ message });

const messageOf = (cause: unknown, fallback: string): string =>
  cause instanceof Error ? cause.message : fallback;

/**
 * Decrypt either archive format.
 *
 * A malformed file and a wrong passphrase stay distinct: the former never
 * needed the passphrase, and the latter means the file itself is intact. No
 * failure carries secret material; callers render them through the CLI's
 * redacting error path.
 */
export const decodeMattraxArchive = (
  text: string,
  passphrase: string,
): Effect.Effect<DecodedMattraxArchive, MalformedArchive | BadPassphrase> =>
  Effect.gen(function* () {
    const parsed = yield* Effect.try({
      try: () => JSON.parse(text) as unknown,
      catch: () => malformed("The file is not a Mattrax JSON archive."),
    });

    if (isCutoverEnvelope(parsed)) {
      const decoded = yield* Effect.tryPromise({
        try: () => decodeCutoverArchive({ archive: text, passphrase }),
        catch: (cause) =>
          cause instanceof CutoverArchiveError && cause.reason === "wrong_passphrase"
            ? new BadPassphrase({ message: cause.message })
            : malformed(messageOf(cause, "This file is not a Mattrax cutover archive.")),
      });

      return {
        kind: "cutover",
        envelope: decoded.envelope,
        payload: decoded.payload,
      } as const;
    }

    const plaintext = yield* Effect.tryPromise({
      try: () => openWithPassphrase(passphrase, parsed as PassphraseEnvelope),
      catch: (cause) =>
        cause instanceof Error && cause.message === WRONG_PASSPHRASE_MESSAGE
          ? new BadPassphrase({ message: cause.message })
          : malformed(messageOf(cause, "The handover archive is malformed.")),
    });

    const document = yield* Effect.try({
      try: () => JSON.parse(plaintext) as unknown,
      catch: () => malformed("The decrypted handover archive is not valid JSON."),
    });

    return { kind: "handover", document } as const;
  });
