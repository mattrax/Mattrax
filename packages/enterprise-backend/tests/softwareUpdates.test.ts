import type { Schema } from "effect";
import { Deferred, Effect, Exit, Fiber, Ref } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import { TestClock } from "effect/testing";
import { beforeAll, describe, expect, it } from "vitest";
import { deriveSoftwareUpdate, parseSofaFeed } from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  loadSoftwareUpdateCatalog,
  MAX_SOFTWARE_UPDATE_CACHE_URLS,
  SoftwareUpdateCache,
  SOFA_MACOS_FEED_ID,
} from "../src/Device/softwareUpdates.ts";
import type { LoadSoftwareUpdateCatalogOptions } from "../src/Device/softwareUpdates.ts";
import { createEnterpriseSchema } from "../src/schema.ts";
import { runEffect } from "./helpers.js";

const schema = createEnterpriseSchema();

type FeedDbRow = {
  id: string;
  sourceUrl: string;
  payload: Schema.Json | null;
  fetchedAt: Date | null;
  checkedAt: Date;
  lastError: string | null;
};

type FeedDbOptions = {
  readonly row?: Partial<FeedDbRow> | null;
  readonly failRead?: boolean;
  readonly failWrite?: boolean;
};

/**
 * A one-table stub with MySQL `ON DUPLICATE KEY UPDATE` replace semantics.
 *
 * The shared test helper appends every insert, which would make a cached-feed
 * test observe stale duplicate rows instead of the row the loader updated.
 */
const makeFeedDb = (options: FeedDbOptions = {}) => {
  const rows: FeedDbRow[] = options.row
    ? [
        {
          id: SOFA_MACOS_FEED_ID,
          sourceUrl: "https://old.example.test/feed.json",
          payload: null,
          fetchedAt: null,
          checkedAt: new Date(0),
          lastError: null,
          ...options.row,
        },
      ]
    : [];

  const failure = () => Effect.fail(new Error("database unavailable"));
  let selects = 0;
  let writes = 0;

  const db = {
    select: () => ({
      from: () => ({
        where: () => ({
          limit: () => {
            selects++;

            return options.failRead ? failure() : Effect.succeed([...rows]);
          },
        }),
      }),
    }),
    insert: () => ({
      values: (value: FeedDbRow) => ({
        onDuplicateKeyUpdate: ({ set }: { set: Partial<FeedDbRow> }) => {
          writes++;

          if (options.failWrite) return failure();

          const existing = rows.find((row) => row.id === value.id);

          if (existing) Object.assign(existing, set);
          else rows.push({ ...value });

          return Effect.void;
        },
      }),
    }),
    update: () => ({
      set: (patch: Partial<FeedDbRow>) => ({
        where: () => {
          writes++;

          if (options.failWrite) return failure();

          const existing = rows[0];

          if (existing) Object.assign(existing, patch);

          return Effect.succeed({ affectedRows: existing ? 1 : 0 });
        },
      }),
    }),
  };

  // SAFETY: the loader only calls select/insert/update with the shapes above;
  // the cast avoids implementing the rest of Drizzle's client surface.
  // oxlint-disable-next-line quality/no-chained-type-assertions -- The loader uses only the select/insert/update shapes above.
  return { db: db as unknown as EnterpriseDb, rows, selects: () => selects, writes: () => writes };
};

const feedBody = (version = "26.7.3") => ({
  UpdateHash: `hash-${version}`,
  OSVersions: [
    {
      OSVersion: "Tahoe 26",
      Latest: {
        ProductVersion: version,
        ReleaseDate: "2026-11-09T00:00:00Z",
        SecurityInfo: "https://support.apple.com/en-us/149718",
        ActivelyExploitedCVEs: [],
      },
      SecurityReleases: [],
    },
  ],
});

const catalog = (version = "26.7.3") => {
  const parsed = parseSofaFeed(feedBody(version));

  if (!parsed) throw new Error("fixture did not parse");

  return parsed;
};

const jsonResponse = (body: Schema.Json, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

const now = new Date("2026-11-20T12:00:00Z");

let feedCounter = 0;

const feedUrl = () => `https://feed.example.test/${++feedCounter}.json`;

const optionsFor = (
  db: EnterpriseDb,
  httpClient: HttpClient.HttpClient | undefined,
  overrides: Partial<LoadSoftwareUpdateCatalogOptions> = {},
): LoadSoftwareUpdateCatalogOptions => ({
  db,
  schema,
  feedUrl: feedUrl(),
  httpClient,
  cache: Effect.runSync(SoftwareUpdateCache.make),
  now,
  cacheTtlMs: 60_000,
  retryAfterFailureMs: 60_000,
  timeoutMs: 50,
  maxBytes: 1_024,
  ...overrides,
});

const clientForFetch = (fetchImpl: typeof globalThis.fetch) =>
  HttpClient.make((request, url, signal) =>
    Effect.promise(() => fetchImpl(url, { signal })).pipe(
      Effect.map((response) => HttpClientResponse.fromWeb(request, response)),
    ),
  );

const countingFetch = (respond: () => Response | Promise<Response>) => {
  let calls = 0;

  const fetchImpl = (async () => {
    calls++;

    return respond();
  }) satisfies typeof globalThis.fetch;

  return { client: clientForFetch(fetchImpl), calls: () => calls };
};

/**
 * The stale-while-revalidate path detaches its refresh. Capture that work and
 * expose a Deferred that completes when it settles, so tests await the refresh
 * itself instead of polling the database for a write that may not have landed.
 */
const trackBackground = () => {
  const done = Deferred.makeUnsafe<void>();

  return {
    done,
    run: (work: Effect.Effect<unknown>) => {
      void Effect.runPromise(
        work.pipe(
          Effect.exit,
          Effect.flatMap(() => Deferred.succeed(done, undefined)),
        ),
      );
    },
  };
};

/** Run an effect whose only timer is the fetch deadline on a virtual clock. */
const runWithClock = <A>(effect: Effect.Effect<A>, started: Effect.Effect<void>) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const fiber = yield* Effect.forkChild(effect, { startImmediately: true });
      // Do not advance the clock before the operation has installed its virtual
      // deadline. A single yieldNow is not a reliable gate under CPU load.
      yield* started;
      yield* TestClock.adjust("100 millis");
      return yield* Fiber.join(fiber);
    }).pipe(Effect.provide(TestClock.layer())),
  );

describe("software update feed cache", () => {
  // The first real fetch/parse pays a one-off decoding cost. Pay it here so
  // any test can be first under --sequence.shuffle.
  beforeAll(async () => {
    const { db } = makeFeedDb();
    const warm = countingFetch(() => jsonResponse(feedBody()));

    await runEffect(loadSoftwareUpdateCatalog(optionsFor(db, warm.client)));
  });

  it("serves a fresh row from the configured URL without fetching", async () => {
    const configured = feedUrl();

    const { db } = makeFeedDb({
      row: {
        sourceUrl: configured,
        payload: catalog(),
        fetchedAt: now,
        checkedAt: now,
      },
    });

    const fetch = countingFetch(() => jsonResponse(feedBody()));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: configured })),
    );

    expect(state.available).toBe(true);
    expect(state.stale).toBe(false);
    expect(fetch.calls()).toBe(0);
  });

  it("serves a warm validated catalog without selecting or decoding the feed", async () => {
    const configured = feedUrl();

    const { db, rows, selects } = makeFeedDb({
      row: {
        sourceUrl: configured,
        payload: catalog(),
        fetchedAt: now,
        checkedAt: now,
      },
    });

    const payload = catalog();
    let payloadReads = 0;

    Object.defineProperty(rows[0]!, "payload", {
      configurable: true,
      get() {
        payloadReads++;

        return payload;
      },
    });

    const fetch = countingFetch(() => jsonResponse(feedBody()));
    const options = optionsFor(db, fetch.client, { feedUrl: configured });
    const first = await runEffect(loadSoftwareUpdateCatalog(options));
    const readsAfterColdLoad = payloadReads;

    Object.defineProperty(rows[0]!, "payload", {
      configurable: true,
      get() {
        throw new Error("warm load read the stored payload");
      },
    });

    const second = await runEffect(loadSoftwareUpdateCatalog(options));

    expect(first.available).toBe(true);
    expect(second.available).toBe(true);
    expect(second.catalog).toBe(first.catalog);
    expect(selects()).toBe(1);
    expect(payloadReads).toBe(readsAfterColdLoad);
    expect(fetch.calls()).toBe(0);
  });

  it("invalidates the memory catalog when the source URL changes", async () => {
    const firstUrl = feedUrl();
    const secondUrl = feedUrl();
    const { db, selects, writes } = makeFeedDb();
    const cache = Effect.runSync(SoftwareUpdateCache.make);
    let version = "26.7.2";
    const fetch = countingFetch(() => jsonResponse(feedBody(version)));

    const first = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: firstUrl, cache })),
    );

    version = "26.7.3";

    const second = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: secondUrl, cache })),
    );

    expect(first.catalog?.majors[0]?.latest.version).toBe("26.7.2");
    expect(second.sourceUrl).toBe(secondUrl);
    expect(second.catalog?.majors[0]?.latest.version).toBe("26.7.3");
    expect(fetch.calls()).toBe(2);
    expect(selects()).toBe(2);
    expect(writes()).toBe(2);
  });

  it("serves an expired memory catalog stale and revalidates it", async () => {
    const configured = feedUrl();
    const { db, rows, selects } = makeFeedDb();
    let version = "26.7.2";
    const fetch = countingFetch(() => jsonResponse(feedBody(version)));
    const background = trackBackground();
    const options = optionsFor(db, fetch.client, {
      feedUrl: configured,
      background: background.run,
    });

    await runEffect(loadSoftwareUpdateCatalog(options));

    version = "26.7.3";

    const expiresAt = new Date(now.getTime() + 60_000);
    const stale = await runEffect(loadSoftwareUpdateCatalog({ ...options, now: expiresAt }));

    expect(stale.available).toBe(true);
    expect(stale.stale).toBe(true);
    expect(stale.error).toBeNull();
    expect(stale.catalog?.majors[0]?.latest.version).toBe("26.7.2");

    await Effect.runPromise(Deferred.await(background.done));
    expect(rows[0]?.fetchedAt?.getTime()).toBe(expiresAt.getTime());

    const fresh = await runEffect(
      loadSoftwareUpdateCatalog({ ...options, now: new Date(expiresAt.getTime() + 1) }),
    );

    expect(fresh.available).toBe(true);
    expect(fresh.stale).toBe(false);
    expect(fresh.catalog?.majors[0]?.latest.version).toBe("26.7.3");
    expect(fetch.calls()).toBe(2);
    expect(selects()).toBe(1);
  });

  it("joins revalidation when the host provides no keep-alive", async () => {
    const configured = feedUrl();
    const { db, rows } = makeFeedDb();
    let version = "26.7.2";
    const fetch = countingFetch(() => jsonResponse(feedBody(version)));
    const options = optionsFor(db, fetch.client, { feedUrl: configured });

    await runEffect(loadSoftwareUpdateCatalog(options));

    version = "26.7.3";

    const expiresAt = new Date(now.getTime() + 60_000);
    const refreshed = await runEffect(loadSoftwareUpdateCatalog({ ...options, now: expiresAt }));

    // Without a request-scoped keep-alive the request joins the refresh and
    // returns the catalogue it just fetched, not the stale pre-refresh value.
    expect(refreshed.stale).toBe(false);
    expect(refreshed.catalog?.majors[0]?.latest.version).toBe("26.7.3");
    expect(fetch.calls()).toBe(2);
    expect(rows[0]?.fetchedAt?.getTime()).toBe(expiresAt.getTime());
  });

  it("bounds the join and hands a slow refresh to the fallback owner", async () => {
    const configured = feedUrl();
    const { db, rows } = makeFeedDb();
    let version = "26.7.2";
    let respond: () => Response | Promise<Response> = () => jsonResponse(feedBody(version));
    const fetch = countingFetch(() => respond());
    const options = optionsFor(db, fetch.client, {
      feedUrl: configured,
      timeoutMs: 5_000,
    });

    await runEffect(loadSoftwareUpdateCatalog(options));

    version = "26.7.3";

    const gate = Deferred.makeUnsafe<void>();
    const backgroundStarted = Deferred.makeUnsafe<void>();
    const backgroundFinished = Deferred.makeUnsafe<void>();
    let responses = 0;

    respond = async () => {
      responses += 1;

      // The first stale attempt is abandoned at the join deadline; the
      // fallback starts a second attempt that owns the refresh.
      if (responses >= 2) await Effect.runPromise(Deferred.succeed(backgroundStarted, undefined));

      await Effect.runPromise(Deferred.await(gate));

      if (responses >= 2) await Effect.runPromise(Deferred.succeed(backgroundFinished, undefined));

      return jsonResponse(feedBody(version));
    };

    const expiresAt = new Date(now.getTime() + 60_000);
    const startedAt = Date.now();
    const state = await runEffect(loadSoftwareUpdateCatalog({ ...options, now: expiresAt }));
    const elapsed = Date.now() - startedAt;

    expect(state.stale).toBe(true);
    expect(elapsed).toBeLessThan(2_000);

    await Effect.runPromise(Deferred.await(backgroundStarted).pipe(Effect.timeout("2 seconds")));
    await Effect.runPromise(Deferred.succeed(gate, undefined));
    await Effect.runPromise(Deferred.await(backgroundFinished).pipe(Effect.timeout("2 seconds")));

    // The fallback refresh published the new catalogue to the shared cache.
    const freshest = await runEffect(
      loadSoftwareUpdateCatalog({ ...options, now: new Date(expiresAt.getTime() + 1) }),
    );

    expect(freshest.stale).toBe(false);
    expect(freshest.catalog?.majors[0]?.latest.version).toBe("26.7.3");
    expect(rows[0]?.fetchedAt?.getTime()).toBe(expiresAt.getTime());
  });

  it("single-flights revalidation for concurrent expired loads", async () => {
    const configured = feedUrl();
    const { db, rows, selects, writes } = makeFeedDb();
    const refreshGate = Deferred.makeUnsafe<void>();
    const refreshFetchStarted = Deferred.makeUnsafe<void>();
    let version = "26.7.2";
    const fetch = countingFetch(async () => {
      if (fetch.calls() === 2) {
        await Effect.runPromise(Deferred.succeed(refreshFetchStarted, undefined));
        await Effect.runPromise(Deferred.await(refreshGate));
      }

      return jsonResponse(feedBody(version));
    });
    const background = trackBackground();
    const options = optionsFor(db, fetch.client, {
      feedUrl: configured,
      background: background.run,
    });

    await runEffect(loadSoftwareUpdateCatalog(options));

    version = "26.7.3";

    const expiresAt = new Date(now.getTime() + 60_000);
    const states = await runEffect(
      Effect.all(
        Array.from({ length: 4 }, () => loadSoftwareUpdateCatalog({ ...options, now: expiresAt })),
        { concurrency: "unbounded" },
      ),
    );

    expect(states.every((state) => state.available && state.stale)).toBe(true);
    expect(states.every((state) => state.catalog?.majors[0]?.latest.version === "26.7.2")).toBe(
      true,
    );

    // Wait for the single background fetch to start, then for the refresh to
    // settle, rather than polling counters with an interval.
    await Effect.runPromise(Deferred.await(refreshFetchStarted));
    expect(fetch.calls()).toBe(2);
    expect(selects()).toBe(1);
    expect(writes()).toBe(1);

    await Effect.runPromise(Deferred.succeed(refreshGate, undefined));
    await Effect.runPromise(Deferred.await(background.done));

    expect(rows[0]?.fetchedAt?.getTime()).toBe(expiresAt.getTime());
    expect(fetch.calls()).toBe(2);
    expect(writes()).toBe(2);
  });

  it("keeps a stale catalog and failure cooldown when revalidation fails", async () => {
    const configured = feedUrl();
    const { db, rows, selects } = makeFeedDb();
    let down = false;
    const fetch = countingFetch(() =>
      down ? jsonResponse({ error: "down" }, 503) : jsonResponse(feedBody()),
    );
    const background = trackBackground();
    const options = optionsFor(db, fetch.client, {
      feedUrl: configured,
      background: background.run,
    });

    await runEffect(loadSoftwareUpdateCatalog(options));

    down = true;

    const expiresAt = new Date(now.getTime() + 60_000);
    const stale = await runEffect(loadSoftwareUpdateCatalog({ ...options, now: expiresAt }));

    expect(stale.available).toBe(true);
    expect(stale.stale).toBe(true);
    expect(stale.error).toBeNull();

    await Effect.runPromise(Deferred.await(background.done));
    expect(rows[0]?.lastError).toBe("http_503");

    const suppressed = await runEffect(
      loadSoftwareUpdateCatalog({ ...options, now: new Date(expiresAt.getTime() + 1_000) }),
    );

    expect(suppressed.available).toBe(true);
    expect(suppressed.stale).toBe(true);
    expect(suppressed.error).toBe("http_503");
    expect(fetch.calls()).toBe(2);
    expect(selects()).toBe(1);
  });

  it("bounds catalog and failure URLs together and prunes expired failures", async () => {
    const cache = Effect.runSync(SoftwareUpdateCache.make);
    const urls = Array.from({ length: MAX_SOFTWARE_UPDATE_CACHE_URLS + 1 }, () => feedUrl());

    for (const [index, configured] of urls.entries()) {
      const { db } = makeFeedDb();
      const fetch = countingFetch(() =>
        index % 2 === 0 ? jsonResponse(feedBody()) : jsonResponse({ error: "down" }, 503),
      );

      await runEffect(
        loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: configured, cache })),
      );
    }

    const entries = Effect.runSync(Ref.get(cache.entries));
    const firstKey = `${SOFA_MACOS_FEED_ID}:${urls[0]}`;
    const lastKey = `${SOFA_MACOS_FEED_ID}:${urls.at(-1)}`;
    const failedKey = `${SOFA_MACOS_FEED_ID}:${urls[1]}`;

    expect(entries.size).toBe(MAX_SOFTWARE_UPDATE_CACHE_URLS);
    expect(entries.has(firstKey)).toBe(false);
    expect(entries.has(lastKey!)).toBe(true);
    expect(entries.get(failedKey!)?.failure?.error).toBe("http_503");

    const { db } = makeFeedDb({
      row: {
        sourceUrl: urls[1],
        checkedAt: now,
        lastError: "http_503",
      },
    });

    await runEffect(
      loadSoftwareUpdateCatalog(
        optionsFor(db, undefined, {
          feedUrl: urls[1],
          cache,
          now: new Date(now.getTime() + 60_001),
        }),
      ),
    );

    expect(Effect.runSync(Ref.get(cache.entries)).has(failedKey!)).toBe(false);
  });

  it("does not rewrite a durable payload source during A to B to A failed revalidation", async () => {
    const firstUrl = feedUrl();
    const secondUrl = feedUrl();
    const { db, rows } = makeFeedDb();
    const cache = Effect.runSync(SoftwareUpdateCache.make);
    let version = "26.7.2";
    let down = false;
    const fetch = countingFetch(() =>
      down ? jsonResponse({ error: "down" }, 503) : jsonResponse(feedBody(version)),
    );
    const background = trackBackground();
    const optionsForUrl = (feedUrl: string) =>
      optionsFor(db, fetch.client, { feedUrl, cache, background: background.run });

    await runEffect(loadSoftwareUpdateCatalog(optionsForUrl(firstUrl)));

    version = "26.7.3";

    await runEffect(loadSoftwareUpdateCatalog(optionsForUrl(secondUrl)));

    down = true;

    const expiresAt = new Date(now.getTime() + 60_000);
    const stale = await runEffect(
      loadSoftwareUpdateCatalog({ ...optionsForUrl(firstUrl), now: expiresAt }),
    );

    expect(stale.stale).toBe(true);
    await Effect.runPromise(Deferred.await(background.done));
    expect(rows[0]?.lastError).toBe("http_503");
    expect(rows[0]?.sourceUrl).toBe(secondUrl);
    expect(rows[0]?.payload).toEqual(catalog("26.7.3"));
  });

  it("times out without throwing", async () => {
    const { db, rows } = makeFeedDb();

    let markStarted!: () => void;
    const started = new Promise<void>((resolve) => {
      markStarted = resolve;
    });
    const fetchImpl = ((_: RequestInfo | URL, init?: RequestInit) => {
      markStarted();
      const signal = init?.signal;

      return new Promise<Response>((_, reject) => {
        const abort = () => reject(Object.assign(new Error("aborted"), { name: "AbortError" }));

        if (!signal) {
          reject(new Error("missing abort signal"));
          return;
        }

        if (signal.aborted) {
          abort();
          return;
        }

        signal.addEventListener("abort", abort, { once: true });
      });
    }) satisfies typeof globalThis.fetch;

    const state = await runWithClock(
      loadSoftwareUpdateCatalog(optionsFor(db, clientForFetch(fetchImpl), { timeoutMs: 1 })),
      Effect.promise(() => started),
    );

    expect(state.error).toBe("timeout");
    expect(state.available).toBe(false);
    expect(rows[0]?.lastError).toBe("timeout");
  });

  it("serves the last good catalog as stale on a non-2xx response", async () => {
    const configured = feedUrl();

    const oldCatalog = catalog("26.7.2");

    const { db, rows } = makeFeedDb({
      row: {
        sourceUrl: configured,
        payload: oldCatalog,
        fetchedAt: new Date(now.getTime() - 120_000),
        checkedAt: new Date(now.getTime() - 120_000),
      },
    });

    const fetch = countingFetch(() => jsonResponse({ error: "down" }, 503));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: configured })),
    );

    expect(state.available).toBe(true);
    expect(state.stale).toBe(true);
    expect(state.catalog?.majors[0]?.latest.version).toBe("26.7.2");
    expect(state.error).toBe("http_503");
    expect(rows[0]?.lastError).toBe("http_503");
  });

  it("suppresses a second refresh inside the failure cooldown", async () => {
    const configured = feedUrl();

    const { db } = makeFeedDb({
      row: {
        sourceUrl: configured,
        payload: catalog(),
        fetchedAt: new Date(now.getTime() - 120_000),
        checkedAt: new Date(now.getTime() - 120_000),
      },
    });

    const fetch = countingFetch(() => jsonResponse({ error: "down" }, 503));

    const options = optionsFor(db, fetch.client, { feedUrl: configured });

    const first = await runEffect(loadSoftwareUpdateCatalog(options));

    const second = await runEffect(
      loadSoftwareUpdateCatalog({
        ...options,
        now: new Date(now.getTime() + 1_000),
      }),
    );

    expect(first.error).toBe("http_503");
    expect(second.error).toBe("http_503");
    expect(fetch.calls()).toBe(1);
  });

  it("shares one refresh between parallel loads", async () => {
    const configured = feedUrl();

    const { db } = makeFeedDb({
      row: {
        sourceUrl: configured,
        payload: catalog(),
        fetchedAt: new Date(now.getTime() - 120_000),
        checkedAt: new Date(now.getTime() - 120_000),
      },
    });

    let releaseFetch!: () => void;
    const fetchGate = new Promise<void>((resolve) => {
      releaseFetch = resolve;
    });
    const fetch = countingFetch(async () => {
      await fetchGate;

      return jsonResponse(feedBody("26.7.3"));
    });

    const options = optionsFor(db, fetch.client, { feedUrl: configured });

    const loads = runEffect(
      Effect.all([loadSoftwareUpdateCatalog(options), loadSoftwareUpdateCatalog(options)], {
        concurrency: "unbounded",
      }),
    );
    releaseFetch();
    const [first, second] = await loads;

    expect(first.available).toBe(true);
    expect(second.available).toBe(true);
    expect(fetch.calls()).toBe(1);
  });

  it("never fetches when the feed is disabled", async () => {
    const { db } = makeFeedDb();

    const fetch = countingFetch(() => jsonResponse(feedBody()));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { disabled: true })),
    );

    expect(state.error).toBe("feed_disabled");
    expect(state.available).toBe(false);
    expect(fetch.calls()).toBe(0);
  });

  it("reports invalid JSON without a catalog", async () => {
    const invalidJson = countingFetch(() => new Response("not-json", { status: 200 }));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(makeFeedDb().db, invalidJson.client)),
    );

    expect(state.error).toBe("invalid_json");
    expect(state.catalog).toBeNull();
  });

  it("reports an invalid feed without a catalog", async () => {
    const invalidFeed = countingFetch(() => jsonResponse({}));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(makeFeedDb().db, invalidFeed.client)),
    );

    expect(state.error).toBe("invalid_feed");
    expect(state.catalog).toBeNull();
  });

  it("returns database_error without fetching when the read fails", async () => {
    const { db } = makeFeedDb({ failRead: true });

    const fetch = countingFetch(() => jsonResponse(feedBody()));

    const state = await runEffect(loadSoftwareUpdateCatalog(optionsFor(db, fetch.client)));

    expect(state.error).toBe("database_error");
    expect(state.available).toBe(false);
    expect(fetch.calls()).toBe(0);
  });

  it("cancels a never-ending body once the byte cap is crossed", async () => {
    const { db } = makeFeedDb();
    let pulls = 0;
    let cancelled = false;

    const body = new ReadableStream<Uint8Array>({
      pull(controller) {
        pulls++;
        controller.enqueue(new Uint8Array(128));
      },
      cancel() {
        cancelled = true;
      },
    });

    const fetch = countingFetch(
      () => new Response(body, { status: 200, headers: { "content-type": "application/json" } }),
    );

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { maxBytes: 64 })),
    );

    expect(state.error).toBe("payload_too_large");
    expect(cancelled).toBe(true);
    expect(pulls).toBeLessThan(5);
  });

  it("keeps an uncached macOS device unknown, never up to date", async () => {
    const { db } = makeFeedDb();

    const fetch = countingFetch(() => jsonResponse({}));

    const state = await runEffect(loadSoftwareUpdateCatalog(optionsFor(db, fetch.client)));

    const info = deriveSoftwareUpdate(
      { proto: "apple", osEdition: "macOS", osVersion: "15.8.3" },
      state.catalog,
    );

    expect(state.catalog).toBeNull();
    expect(info.status).toBe("unknown");
    expect(info.code).toBe("feed_unavailable");
  });

  it("refreshes when the cached row came from a different feed URL", async () => {
    const configured = feedUrl();

    const { db, rows } = makeFeedDb({
      row: {
        sourceUrl: "https://old.example.test/feed.json",
        payload: catalog("15.8.3"),
        fetchedAt: now,
        checkedAt: now,
      },
    });

    const fetch = countingFetch(() => jsonResponse(feedBody("26.7.3")));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: configured })),
    );

    expect(fetch.calls()).toBe(1);
    expect(state.sourceUrl).toBe(configured);
    expect(state.catalog?.majors[0]?.latest.version).toBe("26.7.3");
    expect(rows[0]?.sourceUrl).toBe(configured);
  });

  it("preserves the previous source URL when a changed feed fails", async () => {
    const configured = feedUrl();
    const oldSource = "https://old.example.test/feed.json";

    const { db, rows } = makeFeedDb({
      row: {
        sourceUrl: oldSource,
        payload: catalog("15.8.3"),
        fetchedAt: now,
        checkedAt: now,
      },
    });

    const fetch = countingFetch(() => jsonResponse({ error: "down" }, 500));

    const state = await runEffect(
      loadSoftwareUpdateCatalog(optionsFor(db, fetch.client, { feedUrl: configured })),
    );

    expect(state.sourceUrl).toBe(configured);
    expect(state.stale).toBe(true);
    expect(rows[0]?.sourceUrl).toBe(oldSource);
    expect(rows[0]?.lastError).toBe("http_500");
  });

  it("remembers a failed cache write so the next request does not refetch", async () => {
    const { db } = makeFeedDb({ failWrite: true });

    const fetch = countingFetch(() => jsonResponse(feedBody()));

    const options = optionsFor(db, fetch.client);

    const first = await runEffect(loadSoftwareUpdateCatalog(options));

    const second = await runEffect(
      loadSoftwareUpdateCatalog({
        ...options,
        now: new Date(now.getTime() + 1_000),
      }),
    );

    expect(first.available).toBe(true);
    expect(first.error).toBe("cache_write_failed");
    expect(second.available).toBe(false);
    expect(second.error).toBe("cache_write_failed");
    expect(fetch.calls()).toBe(1);
  });

  it("isolates failure memory between independently built layers", async () => {
    const configured = feedUrl();
    const fetch = countingFetch(() => jsonResponse({ error: "down" }, 503));
    const firstDb = makeFeedDb();
    const secondDb = makeFeedDb();
    const firstCache = Effect.runSync(SoftwareUpdateCache.make);
    const secondCache = Effect.runSync(SoftwareUpdateCache.make);

    const first = await runEffect(
      loadSoftwareUpdateCatalog(
        optionsFor(firstDb.db, fetch.client, { feedUrl: configured, cache: firstCache }),
      ),
    );
    const isolated = await runEffect(
      loadSoftwareUpdateCatalog(
        optionsFor(secondDb.db, fetch.client, { feedUrl: configured, cache: secondCache }),
      ),
    );
    const shared = await runEffect(
      loadSoftwareUpdateCatalog(
        optionsFor(firstDb.db, fetch.client, { feedUrl: configured, cache: firstCache }),
      ),
    );

    expect(first.error).toBe("http_503");
    expect(isolated.error).toBe("http_503");
    expect(shared.error).toBe("http_503");
    expect(fetch.calls()).toBe(2);
  });

  it("propagates refresh interruption and releases the in-flight claim", async () => {
    const result = await runEffect(
      Effect.gen(function* () {
        const cache = yield* SoftwareUpdateCache;
        const fiber = yield* cache.refresh("interrupted", Effect.never).pipe(Effect.forkChild);

        yield* Effect.yieldNow;
        yield* Fiber.interrupt(fiber);

        const interrupted = yield* Fiber.await(fiber);
        const next = yield* cache.refresh(
          "interrupted",
          Effect.succeed({ ok: true, catalog: catalog() }),
        );

        return { interrupted, next };
      }).pipe(Effect.provide(SoftwareUpdateCache.layer)),
    );

    expect(Exit.hasInterrupts(result.interrupted)).toBe(true);
    expect(result.next.ok).toBe(true);
  });
});
