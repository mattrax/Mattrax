import { Effect, Option } from "effect";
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
 * The write is joined inside the request, with a short deadline, rather than
 * detached. A detached fiber is not owned by the request or by the host, so a
 * Worker can freeze it when the response ends and the audit row disappears. A
 * joined write is at worst a bounded delay, and its failure is logged.
 */

/** A wedged database must not hold a sign-in open indefinitely. */
export const LOGIN_ATTEMPT_WRITE_TIMEOUT_MS = 1_000;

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

      // The write is bookkeeping, but it is joined so the request owns it: the
      // fiber cannot outlive the response untracked, and a Worker cannot freeze
      // it before the row is committed. The deadline keeps a wedged database
      // from holding a sign-in open; a timeout only loses the log entry.
      yield* recordObservedLoginAttempt(db.value, {
        path,
        headers: request.headers,
        body,
      }).pipe(
        Effect.timeoutOrElse({
          duration: LOGIN_ATTEMPT_WRITE_TIMEOUT_MS,
          orElse: () => Effect.logWarning("Observed login attempt write timed out"),
        }),
        Effect.catchCause((cause) =>
          Effect.logWarning("Observed login attempt write failed", cause),
        ),
      );

      return HttpServerResponse.fromWeb(web);
    }),
  { global: true },
);
