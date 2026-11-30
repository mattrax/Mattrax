import { createHash } from "node:crypto";
import { Effect, Layer, Runtime } from "effect";
import type { Schema } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";
import { NodeRuntime } from "@effect/platform-node";
import { NodePushTransport } from "@mattrax/apns/node";
import mysql from "mysql2/promise";
import type { RowDataPacket } from "mysql2/promise";
import { databaseConfigFromUrl, mysqlConnectionOptions } from "@mattrax/cloud-services";
import { servicesPortFromEnv } from "./config.ts";
import { apnsRoutes } from "./apns.ts";
import { createRelayAnalytics, createRelayAnalyticsTeardown } from "./analytics.ts";
import { makeHttpServerLayer } from "./server.ts";

/**
 * Legacy Railway entrypoint: the APNs relay only.
 *
 * Billing, licence checkout and the Stripe webhook moved to the Cloudflare
 * Worker (`worker.ts`) backed by D1. Keeping the relay on Node preserves
 * Node HTTP/2 APNs delivery until the push queue is folded into the main
 * application binary, and lets the Worker roll out billing without taking
 * hosted push down.
 *
 * The relay still reads licence hashes from the legacy MySQL
 * `services_deployment_license` table. Keep that table until this process is
 * retired; the Worker's D1 copy is not visible from Railway.
 */
const makeLegacyLicenceLookup = (databaseUrl: string) => {
  const pool = mysql.createPool({
    ...mysqlConnectionOptions(databaseConfigFromUrl(databaseUrl)),
    multipleStatements: false,
    timezone: "Z",
  });

  return {
    lookup: (hash: string) =>
      Effect.tryPromise({
        try: async () => {
          const [rows] = await pool.query<RowDataPacket[]>(
            "SELECT id FROM services_deployment_license WHERE license_key_hash = ? LIMIT 1",
            [hash],
          );
          const id: unknown = rows[0]?.id;

          return typeof id === "string" ? id : undefined;
        },
        catch: (cause) => cause,
      }),
    close: () => pool.end(),
  };
};

const port = servicesPortFromEnv(process.env);
const databaseUrl = process.env.DATABASE_URL?.trim();
const servicesToken = process.env.SERVICES_TOKEN?.trim();

if (!databaseUrl) throw new Error("DATABASE_URL is required");

const relayAnalytics = createRelayAnalytics({
  key: process.env.POSTHOG_KEY,
  host: process.env.POSTHOG_HOST,
  environment: process.env.POSTHOG_ENVIRONMENT,
  release: process.env.MATTRAX_RELEASE,
  warn: (message) => console.warn(message),
});

const licence = makeLegacyLicenceLookup(databaseUrl);
const apns = NodePushTransport();

const json = (body: Schema.Json, status = 200) => HttpServerResponse.jsonUnsafe(body, { status });

const health = Effect.succeed(
  json({
    status: "ok",
    role: "relay",
    apns: apns.name,
    billing: false,
    licenseBilling: false,
    ingest: false,
  }),
);

const routes = Layer.mergeAll(
  // The service origin is machine-facing; people who land here go to the app.
  HttpRouter.add("GET", "/", HttpServerResponse.redirect("https://mattrax.app", { status: 302 })),
  HttpRouter.add("GET", "/health", () => health),
  apnsRoutes({
    token: servicesToken,
    transport: apns,
    analytics: relayAnalytics,
    authorizeLicense: (token) =>
      Effect.gen(function* () {
        const licenseId = yield* licence.lookup(sha256(token));

        return licenseId ? { kind: "licensed", licenseId } : undefined;
      }),
  }),
);

const serverLayer = makeHttpServerLayer(routes, { port, host: "0.0.0.0" });

const analyticsTeardown = createRelayAnalyticsTeardown(relayAnalytics, Runtime.defaultTeardown);
const teardown: Runtime.Teardown = (exit, onExit) =>
  analyticsTeardown(exit, (code) => {
    void licence
      .close()
      .catch((error: unknown) => console.error("mattrax relay: closing MySQL failed", error))
      .finally(() => onExit(code));
  });

NodeRuntime.runMain(Layer.launch(serverLayer as Layer.Layer<unknown, unknown>), {
  teardown,
});

function sha256(value: string) {
  return createHash("sha256").update(value).digest("hex");
}
