import "reflect-metadata";
import "./nodeEnvironment.js";
import path from "node:path";
import { NodeFileSystem } from "@effect/platform-node";
import { Effect } from "effect";
import { createApiRuntime } from "@mattrax/cloud/runtime";
import { databaseConfigFromFields, databaseConfigFromUrl } from "@mattrax/cloud-services";
import { directApns } from "./apns.js";
import { nodeCryptoLayer } from "./cryptoNode.js";
import { fileSystemR2 } from "./r2Node.js";
import { drainBackgroundTasks, idleBackgroundTasks } from "./cloudflareWorkersNode.js";
import { decodeRuntimeBindings } from "./bindings.js";
import type { RuntimeContext, ScheduledController } from "./runtimeBundle.js";

/**
 * Node entry point for the API.
 *
 * The Cloudflare entry takes its configuration from bindings. Here the same
 * shape is assembled from the process environment: Hyperdrive becomes a MySQL
 * connection, the R2 binding becomes a directory, and every plain binding is
 * read from `process.env`. The runtime itself is the shared `app.ts`, so the
 * routes and scheduled work are identical on both hosts.
 */

const runtime = createApiRuntime(nodeCryptoLayer, {
  cacheHandler: true,
  // Unlike the Cloudflare Worker, this process can present a different client
  // certificate per request. Deliver straight to Apple with the tenant's
  // certificate; the background queue turns bulk wake-ups into queued work.
  apns: directApns(),
});

const requireEnv = (name: string): string => {
  const value = process.env[name]?.trim();

  if (!value) throw new Error(`${name} is required`);

  return value;
};

const parseDatabase = () => {
  const url = process.env.DATABASE_URL?.trim();

  if (url) return databaseConfigFromUrl(url);

  return {
    ...databaseConfigFromFields({
      host: requireEnv("DATABASE_HOST"),
      port: process.env.DATABASE_PORT,
      user: requireEnv("DATABASE_USER"),
      password: requireEnv("DATABASE_PASSWORD"),
      database: requireEnv("DATABASE_NAME"),
    }),
  };
};

const dataDirectory = process.env.DATA_DIR?.trim() || "/data";
const database = parseDatabase();
const storage = await Effect.runPromise(
  fileSystemR2({ root: path.join(dataDirectory, "storage") }).pipe(
    Effect.provide(NodeFileSystem.layer),
  ),
);

const bindings = {
  ...process.env,
  ORIGIN: requireEnv("ORIGIN"),
  AUTH_SECRET: requireEnv("AUTH_SECRET"),
  TRUSTED_ORIGINS: process.env.TRUSTED_ORIGINS,
  HYPERDRIVE: {
    host: database.host,
    port: database.port,
    user: database.user,
    password: database.password,
    database: database.database,
    ...(database.ssl ? { ssl: database.ssl } : {}),
  },
  STORAGE: storage,
  CF_VERSION_METADATA: { id: process.env.CF_VERSION_METADATA_ID ?? "selfhost" },
};

// Validate the object bindings the shared runtime reads before it can serve a
// request. The input is an explicit allowlist, not all of `process.env`: a
// stray environment variable called `EMAIL` (or another binding name) must not
// be mistaken for a platform object. `process.env` supplies the plain-text
// settings, which `resolveApiEnv` re-checks when the API bundle loads.
const runtimeBindings = decodeRuntimeBindings({
  HYPERDRIVE: bindings.HYPERDRIVE,
  STORAGE: bindings.STORAGE,
  CF_VERSION_METADATA: bindings.CF_VERSION_METADATA,
});

// SAFETY: the schema above proves every platform binding the runtime reads is
// present; the remaining fields are the generated `Env`'s plain strings,
// populated from `process.env` and validated by the bundle's env schema. The
// explicit `EMAIL` assignment clears a same-named environment string because
// this host configures mail through `MAIL_*`, and must never pass a string to
// the `SendEmail` binding path.
const env = {
  ...bindings,
  ...runtimeBindings,
  EMAIL: runtimeBindings.EMAIL,
} as Env;

export type { RuntimeContext } from "./runtimeBundle.js";

// SAFETY: `RuntimeContext` is exactly the two `ExecutionContext` members the
// runtime calls, plus the Node-only abort signal.
export const fetch = (request: Request, context: RuntimeContext): Promise<Response> =>
  runtime.fetch(request, env, context as ExecutionContext);

// SAFETY: same ExecutionContext subset as `fetch`.
export const scheduled = (
  controller: ScheduledController,
  context: RuntimeContext,
): Promise<void> => runtime.scheduled(controller, env, context as ExecutionContext);

export default { fetch, scheduled };

export const backgroundTasks = { idle: idleBackgroundTasks, drain: drainBackgroundTasks };
