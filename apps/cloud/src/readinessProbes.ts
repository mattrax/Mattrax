import { Db } from "@mattrax/enterprise-core";
import { createProbeCache } from "@mattrax/cloud-services";
import { Effect, Layer } from "effect";
import type { SqlClient } from "effect/sql";
import type { MysqlClient } from "@effect/sql-mysql2";

/**
 * Readiness probes are memoised per binding set for 30 seconds. The storage probe
 * writes, reads and deletes an object, and the database probe opens a scoped
 * pool; running either on every load-balancer poll is billable work with no
 * extra signal. Only successes are cached, so a failed probe is retried on the
 * next poll instead of pinning the failure for the whole window.
 */
export const READINESS_PROBE_TTL_MS = 30_000;

export type ReadinessProbes = {
  readonly database: ReturnType<typeof createProbeCache>;
  readonly storage: ReturnType<typeof createProbeCache>;
  readonly mailer: ReturnType<typeof createProbeCache>;
};

export const createReadinessProbes = (
  ttlMs: number = READINESS_PROBE_TTL_MS,
): ReadinessProbes => ({
  database: createProbeCache(ttlMs),
  storage: createProbeCache(ttlMs),
  mailer: createProbeCache(ttlMs),
});

/**
 * Probe through the host's injected database layer rather than building one for
 * every poll. The layer object is created once per binding set (see
 * `createApiRuntime`) and the caller memoises this probe, so a healthy database
 * is queried at most once per readiness TTL.
 */
export const checkDatabaseReady = (
  database: Layer.Layer<MysqlClient.MysqlClient | SqlClient.SqlClient, unknown>,
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    const db = yield* Db;
    // The cheapest possible round-trip; no tenant data is read.
    yield* db.execute("select 1");
  }).pipe(Effect.provide(Db.layer), Effect.provide(database));
