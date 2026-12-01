import { Cause, Deferred, Effect, Exit, Fiber } from "effect";
import { describe, expect, it } from "vitest";
import { createBackgroundTasks } from "./backgroundTasks.js";

describe("tracked background tasks", () => {
  it("observes failures and removes completed work", async () => {
    const failures: unknown[] = [];
    const tasks = createBackgroundTasks((_operation, cause) => failures.push(cause));
    const cause = new Error("failed");

    tasks.waitUntil(Promise.reject(cause));
    await Effect.runPromise(tasks.idle());

    expect(failures).toEqual([cause]);
    expect(tasks.signal.aborted).toBe(false);
  });

  it("waits for work added by an already running task", async () => {
    const tasks = createBackgroundTasks();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    let finished = false;

    tasks.waitUntil(
      (async () => {
        tasks.waitUntil(gate);
        await gate;
        finished = true;
      })(),
    );
    await Promise.resolve();
    release();
    await Effect.runPromise(tasks.idle());

    expect(finished).toBe(true);
  });

  it("keeps fork idleness separate from unrelated parent work", async () => {
    const parent = createBackgroundTasks();
    const tick = parent.fork();
    let releaseRequest!: () => void;
    let releaseTick!: () => void;
    const request = new Promise<void>((resolve) => {
      releaseRequest = resolve;
    });
    const work = new Promise<void>((resolve) => {
      releaseTick = resolve;
    });
    parent.waitUntil(request);
    tick.waitUntil(work);

    const tickIdle = Effect.runPromise(tick.idle());

    await Promise.resolve();
    releaseTick();
    await tickIdle;

    const parentIdle = Effect.runPromise(parent.idle());

    await Promise.resolve();
    releaseRequest();
    await parentIdle;
  });

  it("tracks forked work in the parent shutdown deadline", async () => {
    const parent = createBackgroundTasks();
    const tick = parent.fork();
    const running = Effect.runPromiseExit(Effect.never, { signal: tick.signal });
    tick.waitUntil(running);

    await expect(Effect.runPromise(parent.drain(5))).resolves.toBe("interrupted");

    expect(tick.signal).toBe(parent.signal);
    const exit = await running;

    expect(Exit.isFailure(exit) && Cause.hasInterruptsOnly(exit.cause)).toBe(true);
  });

  it("drains successful work without interrupting it", async () => {
    const tasks = createBackgroundTasks();
    const gate = await Effect.runPromise(Deferred.make<void>());
    let interrupted = false;
    const running = Effect.runPromiseExit(
      Deferred.await(gate).pipe(
        Effect.onInterrupt(() =>
          Effect.sync(() => {
            interrupted = true;
          }),
        ),
      ),
      { signal: tasks.signal },
    );
    tasks.waitUntil(running);

    const draining = Effect.runPromise(tasks.drain(1_000));
    await Effect.runPromise(Deferred.succeed(gate, undefined));

    await expect(draining).resolves.toBe("drained");
    expect(Exit.isSuccess(await running)).toBe(true);
    expect(interrupted).toBe(false);
  });

  it("aborts the signal when shutdown interrupts the drain waiter", async () => {
    const tasks = createBackgroundTasks();
    const running = Effect.runPromiseExit(Effect.never, { signal: tasks.signal });
    tasks.waitUntil(running);

    const draining = Effect.runFork(tasks.drain(60_000));
    await Effect.runPromise(Effect.yieldNow);
    await Effect.runPromise(Fiber.interrupt(draining));

    expect(tasks.signal.aborted).toBe(true);
    const exit = await running;

    expect(Exit.isFailure(exit) && Cause.hasInterruptsOnly(exit.cause)).toBe(true);
  });

  it("interrupts remaining Effect fibers at the shutdown deadline", async () => {
    const tasks = createBackgroundTasks();
    const running = Effect.runPromiseExit(Effect.never, { signal: tasks.signal });
    tasks.waitUntil(running);

    await expect(Effect.runPromise(tasks.drain(5))).resolves.toBe("interrupted");

    expect(tasks.signal.aborted).toBe(true);
    const exit = await running;

    expect(Exit.isFailure(exit) && Cause.hasInterruptsOnly(exit.cause)).toBe(true);
  });
});
