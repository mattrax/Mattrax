import { Context, Data, Effect, Layer, Option, Schedule } from "effect";
import { verifyEmailToken } from "email-verification-api";
import type { VerifyEmailTokenInput } from "email-verification-api";

/**
 * Email Verification API (EVP) for guest sign-up.
 *
 * The browser fills a hidden token input when its mailbox provider can vouch
 * for the address inline. Verification is strictly an optimisation: without a
 * token, a matching session nonce, or a successful verification, the caller
 * sends the ordinary emailed code. Nothing here may throw into the request.
 */
export type RegistrationEmailProof = {
  readonly email: string;
  /** The relying-party origin the browser was on. */
  readonly audience: string;
  /** SD-JWT+KB presentation, when the browser filled one. */
  readonly token: string | undefined;
  /** Nonce submitted with the token. */
  readonly nonce: string | undefined;
  /** Nonce this browser was actually issued (from the sign-up cookie). */
  readonly sessionNonce: string | undefined;
};

/**
 * The relying-party origin the browser was on. The request carries the public
 * origin the web Worker saw (a self-host may be reached over a loopback or
 * service-binding URL); only a usable HTTP(S) origin is accepted.
 */
export const registrationAudience = (
  configured: string,
  header: string | undefined,
  requestUrl?: string,
): string => {
  // The public-origin header is authoritative when a proxy saw the browser's
  // host. A direct API route can still carry the real host in its own URL. The
  // configured deployment origin is the last resort.
  for (const candidate of [header?.trim(), requestUrl, configured]) {
    if (!candidate) continue;

    try {
      const url = new URL(candidate);

      if (url.protocol === "https:" || url.hostname === "localhost") return url.origin;
    } catch {
      // Try the next source.
    }
  }

  return configured;
};

/**
 * True when there is a complete token/nonce pair and the nonce is the one this
 * browser session was given. A token without that binding is ignored, so a
 * nonce from another session (or a stale form) is rejected before any network
 * work happens.
 */
export const registrationTokenAttempted = (proof: RegistrationEmailProof): boolean =>
  Boolean(proof.token && proof.nonce && proof.sessionNonce === proof.nonce);

/** A verifier that never answers must not hold the sign-up button open. */
export const REGISTRATION_VERIFICATION_TIMEOUT_MS = 10_000;

/** One retry covers a transient issuer/network blip without stalling sign-up. */
export const REGISTRATION_VERIFICATION_RETRY_ATTEMPTS = 1;

const REGISTRATION_VERIFICATION_RETRY_BASE_DELAY_MS = 100;

/** The verifier port failed, stalled, or returned an unusable result. */
export class RegistrationTokenVerificationError extends Data.TaggedError(
  "RegistrationTokenVerificationError",
)<{
  readonly reason: "timeout" | "unavailable";
  readonly message: string;
  readonly cause?: unknown;
}> {}

/**
 * Verify a browser token through the Effect context. A missing binding is
 * `false`; the issuer is only contacted for a complete token/nonce pair.
 * A verifier timeout or failure is a typed `RegistrationTokenVerificationError`
 * that the sign-up handler logs before falling back to the emailed code.
 *
 * The live verifier talks to the real issuer; tests provide a fake with
 * `Effect.provideService(RegistrationTokenVerifier, ...)` rather than mocking
 * the issuer module.
 */
export class RegistrationTokenVerifier extends Context.Service<
  RegistrationTokenVerifier,
  RegistrationTokenVerifier.Service
>()("@mattrax/enterprise-api/RegistrationTokenVerifier") {}

export namespace RegistrationTokenVerifier {
  export interface Service {
    readonly verify: (
      input: VerifyEmailTokenInput,
    ) => Effect.Effect<{ readonly ok: boolean }, RegistrationTokenVerificationError>;
  }

  export const liveService = RegistrationTokenVerifier.of({
    verify: (input) =>
      Effect.tryPromise({
        try: () => verifyEmailToken(input),
        catch: (cause) =>
          new RegistrationTokenVerificationError({
            reason: "unavailable",
            message: "The email verification issuer could not be reached.",
            cause,
          }),
      }),
  });

  export const live = Layer.succeed(RegistrationTokenVerifier, liveService);
}

export const proveRegistrationEmail = (
  proof: RegistrationEmailProof,
  options: { readonly timeoutMs?: number; readonly retryAttempts?: number } = {},
): Effect.Effect<boolean, RegistrationTokenVerificationError> => {
  if (!registrationTokenAttempted(proof) || !proof.token || !proof.nonce)
    return Effect.succeed(false);

  return Effect.gen(function* () {
    // Deployments without an explicit layer keep the real issuer, so adding
    // this port never changes production behaviour.
    const provided = yield* Effect.serviceOption(RegistrationTokenVerifier);
    const verifier = Option.getOrElse(provided, () => RegistrationTokenVerifier.liveService);
    const timeoutMs = options.timeoutMs ?? REGISTRATION_VERIFICATION_TIMEOUT_MS;

    const result = yield* verifier
      .verify({
        email: proof.email,
        token: proof.token!,
        nonce: proof.nonce!,
        audience: proof.audience,
        // The person is waiting on the sign-up button; never let issuer or DNS
        // trouble stall it beyond an interactive budget.
        timeoutMs,
        timeouts: {
          resolveTxtMs: 2_000,
          resolveHostMs: 2_000,
          metadataFetchMs: 4_000,
          jwksFetchMs: 4_000,
        },
      })
      .pipe(
        Effect.retry({
          schedule: Schedule.exponential(REGISTRATION_VERIFICATION_RETRY_BASE_DELAY_MS),
          times: options.retryAttempts ?? REGISTRATION_VERIFICATION_RETRY_ATTEMPTS,
        }),
        Effect.timeoutOrElse({
          duration: timeoutMs,
          orElse: () =>
            Effect.fail(
              new RegistrationTokenVerificationError({
                reason: "timeout",
                message: `The email verification issuer did not answer within ${timeoutMs}ms.`,
                cause: new Error("email verification timed out"),
              }),
            ),
        }),
      );

    // The library's success is a discriminated `{ ok: true, value }` result;
    // anything else (including a shape from a future version) is not proof.
    return result.ok === true;
  });
};
