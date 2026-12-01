import { Deferred, Effect, Exit, Fiber, Ref } from "effect";

import { describe, expect, it } from "vitest";
import { createProbeCache } from "./probeCache.js";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

describe("readiness probe cache", () => {
  it("probes once and serves the cached result inside the window", async () => {
    let now = 1_000;
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => now);

    const probe = Ref.updateAndGet(calls, (count) => count + 1);

    await expect(run(cache.get(probe))).resolves.toBe(1);
    now += 1_000;
    await expect(run(cache.get(probe))).resolves.toBe(1);
    now += 28_999;
    await expect(run(cache.get(probe))).resolves.toBe(1);

    expect(await run(Ref.get(calls))).toBe(1);
  });

  it("probes again once the window expires", async () => {
    let now = 1_000;
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => now);

    const probe = Ref.updateAndGet(calls, (count) => count + 1);

    await run(cache.get(probe));
    now += 30_000;

    await expect(run(cache.get(probe))).resolves.toBe(2);
    expect(await run(Ref.get(calls))).toBe(2);
  });

  it("shares one probe between concurrent polls", async () => {
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => 1_000);

    const probe = Ref.updateAndGet(calls, (count) => count + 1).pipe(
      Effect.tap(() => Effect.yieldNow),
    );

    const results = await run(
      Effect.all([cache.get(probe), cache.get(probe), cache.get(probe)], { concurrency: 3 }),
    );

    expect(results).toEqual([1, 1, 1]);
    expect(await run(Ref.get(calls))).toBe(1);
  });

  it("does not cache a failure for the window, so the next poll probes again", async () => {
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => 1_000);

    const probe = Ref.updateAndGet(calls, (count) => count + 1).pipe(
      Effect.flatMap((count) => Effect.fail(new Error(`storage unavailable ${count}`))),
    );

    const first = await run(Effect.flip(cache.get(probe)));

    expect(first.message).toBe("storage unavailable 1");

    // Still inside the TTL, but the failure was not pinned: the probe runs
    // again rather than replaying the same failed result.
    const second = await run(Effect.flip(cache.get(probe)));

    expect(second.message).toBe("storage unavailable 2");
    expect(await run(Ref.get(calls))).toBe(2);
  });

  it("shares a failed probe between polls that join it", async () => {
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => 1_000);

    const probe = Ref.updateAndGet(calls, (count) => count + 1).pipe(
      Effect.andThen(Effect.yieldNow),
      Effect.andThen(Effect.fail(new Error("storage unavailable"))),
    );

    const results = await run(
      Effect.all([Effect.exit(cache.get(probe)), Effect.exit(cache.get(probe))], {
        concurrency: 2,
      }),
    );

    expect(results.every((exit) => Exit.isFailure(exit))).toBe(true);
    expect(await run(Ref.get(calls))).toBe(1);
  });

  it("does not pin a failure when the caller that started the probe is cancelled", async () => {
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => 1_000);

    const started = Deferred.makeUnsafe<void>();
    const release = Deferred.makeUnsafe<void>();

    const probe = Effect.gen(function* () {
      yield* Ref.updateAndGet(calls, (count) => count + 1);
      yield* Deferred.succeed(started, undefined);
      yield* Deferred.await(release);

      return yield* Effect.fail(new Error("storage unavailable"));
    });

    const result = await run(
      Effect.gen(function* () {
        const creator = yield* Effect.forkChild(cache.get(probe).pipe(Effect.exit), {
          startImmediately: true,
        });
        yield* Deferred.await(started);

        // A second poll joins the in-flight attempt while the creator is still
        // alive, then the creator is cancelled before the probe fails.
        const joiner = yield* Effect.forkChild(cache.get(probe).pipe(Effect.exit), {
          startImmediately: true,
        });
        yield* Effect.yieldNow;
        yield* Fiber.interrupt(creator);
        yield* Deferred.succeed(release, undefined);

        const joinerExit = yield* Fiber.join(joiner);
        // Still inside the TTL: this must probe again, not replay the failure.
        const next = yield* Effect.flip(cache.get(probe));

        return { joinerExit, next, calls: yield* Ref.get(calls) };
      }),
    );

    expect(Exit.isFailure(result.joinerExit)).toBe(true);
    expect(result.next.message).toBe("storage unavailable");
    expect(result.calls).toBe(2);
  });

  it("forgets the memo when cleared", async () => {
    const calls = await run(Ref.make(0));
    const cache = createProbeCache(30_000, () => 1_000);

    const probe = Ref.updateAndGet(calls, (count) => count + 1);

    await run(cache.get(probe));
    cache.clear();
    await expect(run(cache.get(probe))).resolves.toBe(2);

    expect(await run(Ref.get(calls))).toBe(2);
  });
});
