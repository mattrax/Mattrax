import { Context, Effect, Option } from "effect";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import { isObservedSignInPath, recordObservedLoginAttempt } from "@mattrax/enterprise-backend";
import { normalisePath } from "./rateLimit.js";

/**
 * Observe the shared auth library's sign-in actions.
 *
 * The library owns session creation and its lifecycle hooks only run after a
 * committed success, with no request context and no failure event. Its HTTP
 * surface is the one place that sees both outcomes and the request that
 * produced them, so this global middleware reads the small JSON envelope the
 * action returned and writes one row when it names a completed session or a
 * rejection.
 *
 * It never changes the response. A missing database service or a failed write
 * only loses the log entry.
 *
 * The write is owned by the host invocation when a keep-alive is available
 * ({@link LoginAttemptBackground}); otherwise it is joined with a short deadline.
 * A client abort cannot cancel host-owned work, so the audit row survives the
 * response; the deadline only bounds the database wait.
 */

/** A wedged database must not hold a sign-in open indefinitely. */
export const LOGIN_ATTEMPT_WRITE_TIMEOUT_MS = 1_000;

/**
 * Request-scoped host hook, backed by `ctx.waitUntil` on Cloudflare Workers
 * and by the drainable background-task set on the self-hosted Node runtime.
 */
export class LoginAttemptBackground extends Context.Service<
  LoginAttemptBackground,
  {
    readonly run: (effect: Effect.Effect<unknown>) => void;
  }
>()("@mattrax/cloud-services/LoginAttemptBackground") {}

/** Optional structured sink for audit-write failures; defaults to a log. */
export class LoginAttemptDiagnostics extends Context.Service<
  LoginAttemptDiagnostics,
  {
    readonly warn: (message: string, cause?: unknown) => Effect.Effect<void>;
  }
>()("@mattrax/cloud-services/LoginAttemptDiagnostics") {}

const reportLoginAttemptFailure = (message: string, cause?: unknown): Effect.Effect<void> =>
  Effect.gen(function* () {
    const diagnostics = yield* Effect.serviceOption(LoginAttemptDiagnostics);

    if (Option.isSome(diagnostics)) return yield* diagnostics.value.warn(message, cause);

    yield* Effect.logWarning(message, cause);
  });

export const loginAttemptObserver = HttpRouter.middleware(
  (handler) =>
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      // Match the same normalised form the rate limiter and router use:
      // `/API/V1//completePasskeySignIn/` is a sign-in completion too.
      const path = normalisePath(new URL(request.url, "http://localhost").pathname);

      const response = yield* handler;

      if (!isObservedSignInPath(path)) return response;

      const db = yield* Effect.serviceOption(Db);

      if (Option.isNone(db)) return response;

      const web = HttpServerResponse.toWeb(response);

      const body = yield* Effect.promise(async () => {
        try {
          // The action envelope is small JSON. The auth library's response body
          // wraps a one-shot stream, so read a tee of the web response rather
          // than the response itself: the original branch stays sendable.
          return await web.clone().text();
        } catch {
          return null;
        }
      });

      // The write is bookkeeping, but it must not be lost to a client abort or
      // a frozen Worker. Give it to the host's keep-alive when one is wired; the
      // separate invocation-owned fiber is not cancelled by the response. The
      // fallback joins it for callers without a host hook (tests, embedders).
      const write = recordObservedLoginAttempt(db.value, {
        path,
        headers: request.headers,
        body,
      }).pipe(
        Effect.timeoutOrElse({
          duration: LOGIN_ATTEMPT_WRITE_TIMEOUT_MS,
          orElse: () => reportLoginAttemptFailure("Observed login attempt write timed out"),
        }),
        Effect.catchCause((cause) =>
          reportLoginAttemptFailure("Observed login attempt write failed", cause),
        ),
      );
      const background = yield* Effect.serviceOption(LoginAttemptBackground);

      if (Option.isSome(background)) background.value.run(write);
      else yield* write;

      return HttpServerResponse.fromWeb(web);
    }),
  { global: true },
);
