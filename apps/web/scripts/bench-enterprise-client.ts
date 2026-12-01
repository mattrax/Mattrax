#!/usr/bin/env node
/**
 * Enterprise typed-client construction benchmark.
 *
 * Building the typed client reflects over the whole HTTP API and constructs a
 * codec per endpoint. This measures that setup with and without the shared
 * cache used by `apps/web/src/lib/enterprise/transport.ts`, without sending a
 * request:
 *
 *   pnpm bench:client
 *
 * The committed artifact is `bench/enterprise-client-setup.json`; timings are
 * a snapshot of one machine and prove the relative setup cost, not an API
 * latency budget.
 */
import { Effect } from "effect";
import { HttpClient } from "effect/http";
import { makeEnterpriseClient } from "@mattrax/enterprise-domain/client";
import { createClientCache } from "../src/lib/enterprise/client-cache";

const iterations = 50;
const runs = 5;
const transport = HttpClient.make(() => Effect.die("benchmark does not send requests"));

const build = () =>
  Effect.runSync(
    makeEnterpriseClient({ baseUrl: "https://bench.invalid" }).pipe(
      Effect.provideService(HttpClient.HttpClient, transport),
    ),
  );

/** Nanoseconds per client, so the cache hit is not rounded to zero. */
const measure = (effect: () => unknown) => {
  const started = process.hrtime.bigint();

  for (let index = 0; index < iterations; index++) effect();

  return Number(process.hrtime.bigint() - started) / iterations;
};

const summarize = (name: string, samples: number[]) => {
  const sorted = [...samples].sort((left, right) => left - right);
  const medianNs = sorted[Math.floor(sorted.length / 2)] ?? 0;

  return {
    name,
    medianNsPerClient: Math.round(medianNs),
    medianMsPerClient: Number((medianNs / 1_000_000).toFixed(4)),
    minNsPerClient: Math.round(sorted[0] ?? 0),
    maxNsPerClient: Math.round(sorted.at(-1) ?? 0),
  };
};

// Warm the JIT and the module-level reflection work before sampling.
for (let index = 0; index < 3; index++) build();

const uncachedSamples = Array.from({ length: runs }, () => measure(build));
const cache = createClientCache();
cache(transport, "bench", build);

const cachedSamples = Array.from({ length: runs }, () =>
  measure(() => cache(transport, "bench", build)),
);

const uncached = summarize("uncached build", uncachedSamples);
const cached = summarize("cached lookup", cachedSamples);

process.stdout.write(
  JSON.stringify(
    {
      label: "enterprise typed-client construction",
      generatedAt: new Date().toISOString(),
      iterationsPerRun: iterations,
      runs,
      results: [uncached, cached],
      speedup: Number(
        (uncached.medianNsPerClient / Math.max(cached.medianNsPerClient, 1)).toFixed(0),
      ),
      note: "No requests are sent; this measures synchronous client/codec setup only.",
    },
    null,
    2,
  ) + "\n",
);
