import { randomUUID } from "node:crypto";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { createCronLock } from "./cronLock.js";

const url = process.env.TEST_MYSQL_URL?.trim();

/**
 * Opt-in real-MySQL check for the advisory lock. It catches the fake-lock
 * mistakes a unit test cannot: GET_LOCK returning NULL, session ownership, and
 * a second connection observing the lock. Run with TEST_MYSQL_URL pointing at
 * a disposable loopback database.
 */
describe.skipIf(!url)("cron advisory lock (real MySQL)", () => {
  it("lets a second connection skip while the first holds the tick", async () => {
    const origin = `https://cron-lock-${randomUUID()}.test`;
    const options = {
      databaseUrl: url ?? "",
      origin,
      log: (): void => {},
    };
    const leader = createCronLock(options);
    const follower = createCronLock(options);
    let entered!: () => void;
    const tickStarted = new Promise<void>((resolve) => {
      entered = resolve;
    });
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });

    const running = Effect.runPromise(
      leader.run(
        Effect.gen(function* () {
          entered();
          yield* Effect.promise(() => gate);
        }),
      ),
    );

    await tickStarted;
    await expect(Effect.runPromise(follower.run(Effect.succeed("follower")))).resolves.toBe(
      undefined,
    );

    release();
    await expect(running).resolves.toBeUndefined();
  });
});
