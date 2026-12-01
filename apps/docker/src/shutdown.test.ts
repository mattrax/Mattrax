import { Effect, Scope } from "effect";
import { describe, expect, it } from "vitest";
import { shutdown } from "./shutdown.js";
import type { Drainable } from "./shutdown.js";

const stopCron = () => {
  let idleCalls = 0;

  return Object.assign(() => {}, {
    idle: () => {
      idleCalls += 1;

      return Effect.void;
    },
    idleCalls: () => idleCalls,
  });
};

const drainable = (
  result: "drained" | "interrupted" | Error = "drained",
): Drainable & { calls: number } => {
  const drainable = {
    calls: 0,
    drain: () => {
      drainable.calls += 1;

      // A rejecting drain is an unexpected failure, not a typed one.
      return result instanceof Error ? Effect.die(result) : Effect.succeed(result);
    },
  };

  return drainable;
};

const logs = () => {
  const entries: string[] = [];

  return {
    entries,
    log: (message: string) => entries.push(message),
    warn: (message: string) => entries.push(message),
    error: (message: string, cause: unknown) =>
      entries.push(`${message}: ${cause instanceof Error ? cause.message : String(cause)}`),
  };
};

describe("self-host shutdown", () => {
  it("drains background work and closes the request scope", async () => {
    const scope = await Effect.runPromise(Scope.make());
    const tasks = drainable();
    const cron = stopCron();
    const output = logs();

    const code = await Effect.runPromise(
      shutdown({
        signal: "SIGTERM",
        serverClosed: Effect.void,
        requestScope: scope,
        backgroundTasks: tasks,
        stopCron: cron,
        ...output,
      }),
    );

    expect(code).toBe(0);
    expect(tasks.calls).toBe(1);
    expect(cron.idleCalls()).toBe(1);
    expect(output.entries).toContain("mattrax self-host: SIGTERM received, shutting down");
  });

  it("returns a failure code when the request scope cannot be closed", async () => {
    const scope = await Effect.runPromise(Scope.make());
    await Effect.runPromise(Scope.addFinalizer(scope, Effect.die(new Error("scope close failed"))));
    const output = logs();

    const code = await Effect.runPromise(
      shutdown({
        signal: "SIGTERM",
        serverClosed: Effect.void,
        requestScope: scope,
        backgroundTasks: drainable(),
        stopCron: stopCron(),
        ...output,
      }),
    );

    expect(code).toBe(1);
    expect(output.entries.some((entry) => entry.includes("shutdown failed"))).toBe(true);
  });

  it("returns a failure code when a drain rejects instead of crashing the signal handler", async () => {
    const scope = await Effect.runPromise(Scope.make());
    const output = logs();

    const code = await Effect.runPromise(
      shutdown({
        signal: "SIGINT",
        serverClosed: Effect.void,
        requestScope: scope,
        backgroundTasks: drainable(new Error("drain exploded")),
        stopCron: stopCron(),
        ...output,
      }),
    );

    expect(code).toBe(1);
    expect(output.entries.some((entry) => entry.includes("drain exploded"))).toBe(true);
  });

  it("closes the request scope when a hung request outlives the deadline", async () => {
    const scope = await Effect.runPromise(Scope.make());
    let finalized = false;
    await Effect.runPromise(
      Scope.addFinalizer(
        scope,
        Effect.sync(() => {
          finalized = true;
        }),
      ),
    );
    const output = logs();

    const code = await Effect.runPromise(
      shutdown({
        signal: "SIGTERM",
        // A request fiber keeps this unresolved until the scope is closed.
        serverClosed: Effect.never,
        requestScope: scope,
        backgroundTasks: drainable(),
        stopCron: stopCron(),
        deadlineMs: 10,
        ...output,
      }),
    );

    expect(code).toBe(0);
    expect(finalized).toBe(true);
    expect(output.entries.some((entry) => entry.includes("shutdown deadline reached"))).toBe(true);
  });

  it("warns when background work outlives the shutdown deadline", async () => {
    const scope = await Effect.runPromise(Scope.make());
    const output = logs();

    const code = await Effect.runPromise(
      shutdown({
        signal: "SIGTERM",
        serverClosed: Effect.void,
        requestScope: scope,
        backgroundTasks: drainable("interrupted"),
        stopCron: stopCron(),
        ...output,
      }),
    );

    expect(code).toBe(0);
    expect(output.entries.some((entry) => entry.includes("exceeded the shutdown deadline"))).toBe(
      true,
    );
  });
});
