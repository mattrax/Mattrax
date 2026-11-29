import { createServer } from "node:http";
import type { IncomingMessage, ServerResponse } from "node:http";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { DAILY_CRON, HOURLY_CRON } from "@mattrax/cloud-services";
import { Cause, Effect, Exit, Scope } from "effect";
import { createBackgroundTasks } from "./backgroundTasks.js";
import { runtimeConfigFromEnv } from "./config.js";
import { startCronScheduler } from "./cron.js";
import { migrate } from "./migrate.js";
import { makeApiHttpHandler } from "./httpBridge.js";
import type { ApiRuntime, RuntimeContext } from "./httpBridge.js";
import { SHUTDOWN_DEADLINE_MS, SHUTDOWN_FORCE_EXIT_MS, shutdown } from "./shutdown.js";

/**
 * Self-hosted Node runtime.
 *
 * Two entry points share one HTTP port: `/api`, `/mdm` and `/scim` go to the API
 * build, everything else to the dashboard's Solid SSR server. The API's
 * scheduled jobs run from the Effect scheduler in this process instead of a
 * platform cron trigger.
 */

type WebRuntime = {
  listener: (request: IncomingMessage, response: ServerResponse) => void;
};

// Validate host and database configuration before importing the API bundle or
// running migrations. Invalid values fail the container immediately.
const config = runtimeConfigFromEnv(process.env);
const { host, port, origin, databaseUrl, skipMigrations } = config;
const root = path.resolve(import.meta.dirname, "..");

// SAFETY: the staged layout places the two bundles at these paths and each
// exports the shape declared above.
const api = (await import(pathToFileURL(path.join(root, "api/node.js")).href)) as ApiRuntime;

// SAFETY: same staged layout; the dashboard host exports `listener`.
const web = (await import(pathToFileURL(path.join(root, "web/server/node.js")).href)) as WebRuntime;

const backgroundTasks = createBackgroundTasks();
const context: RuntimeContext = {
  waitUntil: backgroundTasks.waitUntil,
  passThroughOnException: () => {},
  signal: backgroundTasks.signal,
};

const apiPath = (pathname: string): boolean =>
  pathname === "/api" ||
  pathname.startsWith("/api/") ||
  pathname === "/mdm" ||
  pathname.startsWith("/mdm/") ||
  pathname === "/scim" ||
  pathname.startsWith("/scim/");

// A single Effect scope owns every API request fiber. NodeHttpServer handles
// streaming, client disconnects and post-header failures without allowing this
// bridge to append a second error body.
const requestScope = await Effect.runPromise(Scope.make());
const apiHandler = await Effect.runPromise(makeApiHttpHandler(api, context, requestScope));

const server = createServer((request, response) => {
  const pathname = new URL(request.url ?? "/", origin).pathname;

  if (!apiPath(pathname)) {
    web.listener(request, response);

    return;
  }

  apiHandler(request, response);
});

if (!skipMigrations)
  await migrate({ databaseUrl, migrationsDirectory: path.join(root, "migrations") });

// The Worker deployment declares the same triggers from these constants, so a
// schedule change cannot leave the two hosts firing on different minutes.
const stopCron = startCronScheduler({
  expressions: [DAILY_CRON, HOURLY_CRON],
  trigger: (cron) =>
    Effect.gen(function* () {
      // Only work registered by this tick may hold the overlap guard. Request
      // analytics and other process-wide work stay in the shutdown collector.
      const tickTasks = backgroundTasks.fork();

      yield* Effect.promise(() =>
        api.scheduled(
          // SAFETY: `ScheduledController` only requires the cron expression and
          // schedule time for these handlers; `noRetry` is a no-op in-process.
          {
            cron,
            scheduledTime: Date.now(),
            noRetry: () => {},
          },
          { ...context, waitUntil: tickTasks.waitUntil, signal: tickTasks.signal },
        ),
      );
      // scheduled returns after registering Workers waitUntil work. Keep the
      // scheduler's running guard set until this tick's jobs actually finish.
      yield* tickTasks.idle();
    }),
  log: (message) => console.log(message),
});

server.listen(port, host, () => {
  console.log(`mattrax self-host: listening on http://${host}:${port}`);
});

let shuttingDown = false;

/**
 * Run the graceful path. The force timer is a hard cap strictly above the
 * graceful deadline: if it fires, the shutdown did not finish, so the process
 * must not report success. Both the scope close and the shutdown promise
 * itself are observed, so a failed or hanging close can never become an
 * unhandled rejection.
 */
const shutdownOnSignal = (signal: string): void => {
  if (shuttingDown) return;
  shuttingDown = true;

  const forceExit = setTimeout(() => {
    console.error("mattrax self-host: shutdown exceeded its deadline; forcing exit");
    // Nothing is left to drain. Drop hung requests and keep-alive sockets so
    // the process can exit, then report the failed shutdown.
    server.closeAllConnections();
    void Effect.runPromise(Scope.close(requestScope, Exit.void))
      .catch((error: unknown) =>
        console.error("mattrax self-host: closing the request scope failed", error),
      )
      .finally(() => process.exit(1));
  }, SHUTDOWN_FORCE_EXIT_MS);
  forceExit.unref();

  // Completed requests may be holding keep-alive sockets; close them so
  // `server.close()` does not wait for them until the deadline.
  server.closeIdleConnections();

  // The API bundle reports its collectors with Promise-based Workers shapes;
  // adapt them once so shutdown composes a single Effect.
  const apiBackgroundTasks = api.backgroundTasks
    ? {
        drain: (deadlineMs: number) => Effect.promise(() => api.backgroundTasks!.drain(deadlineMs)),
      }
    : undefined;

  void Effect.runPromise(
    shutdown({
      signal,
      serverClosed: Effect.callback<void>((resume) => {
        server.close(() => resume(Effect.void));
      }),
      requestScope,
      backgroundTasks,
      apiBackgroundTasks,
      stopCron,
      deadlineMs: SHUTDOWN_DEADLINE_MS,
    }).pipe(
      Effect.tap((code) =>
        Effect.sync(() => {
          clearTimeout(forceExit);
          process.exit(code);
        }),
      ),
      Effect.catchCause((cause) =>
        Effect.sync(() => {
          console.error("mattrax self-host: shutdown failed", Cause.squash(cause));
          clearTimeout(forceExit);
          process.exit(1);
        }),
      ),
    ),
  );
};

for (const signal of ["SIGTERM", "SIGINT"] as const)
  process.once(signal, () => shutdownOnSignal(signal));
