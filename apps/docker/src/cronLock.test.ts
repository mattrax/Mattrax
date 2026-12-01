import { Effect, Exit, Fiber } from "effect";
import { describe, expect, it } from "vitest";
import { createCronLock, cronLockName } from "./cronLock.js";
import type { CronLockConnection } from "./cronLock.js";

const asRows = <T extends unknown[]>(rows: unknown[]): T => rows as T;

/** One MySQL server's advisory-lock namespace shared by fake connections. */
const fakeMysql = (options: { releaseNever?: boolean; endNever?: boolean } = {}) => {
  const locks = new Set<string>();
  const released: string[] = [];
  const ended: number[] = [];
  const destroyed: number[] = [];
  let connections = 0;
  let resolveAcquired!: () => void;
  const acquired = new Promise<void>((resolve) => {
    resolveAcquired = resolve;
  });

  class Connection implements CronLockConnection {
    private readonly held = new Set<string>();

    constructor(private readonly id: number) {}

    async query<T extends unknown[] = unknown[]>(
      sql: string,
      values?: Array<unknown>,
    ): Promise<[T, unknown]> {
      if (sql.startsWith("SELECT GET_LOCK")) {
        const name = String(values?.[0]);
        const acquired = !locks.has(name);

        if (acquired) {
          locks.add(name);
          this.held.add(name);
          resolveAcquired();
        }

        return [asRows<T>([{ acquired: acquired ? 1 : 0 }]), []];
      }

      if (sql.startsWith("SELECT RELEASE_LOCK")) {
        const name = String(values?.[0]);

        if (options.releaseNever) return new Promise<never>(() => {});

        locks.delete(name);
        this.held.delete(name);
        released.push(name);

        return [asRows<T>([]), []];
      }

      return [asRows<T>([]), []];
    }

    async end(): Promise<void> {
      if (options.endNever) return new Promise<never>(() => {});

      ended.push(this.id);
      for (const name of this.held) locks.delete(name);
      this.held.clear();
    }

    destroy(): void {
      destroyed.push(this.id);
      for (const name of this.held) locks.delete(name);
      this.held.clear();
    }
  }

  return {
    locks,
    released,
    ended,
    destroyed,
    acquired,
    connect: async (): Promise<CronLockConnection> => {
      connections += 1;

      return new Connection(connections);
    },
  };
};

const options = (server: ReturnType<typeof fakeMysql>) => ({
  databaseUrl: "mysql://user:pass@database.example.com/mattrax",
  origin: "https://mattrax.example.com",
  lockName: "test_cron",
  connect: server.connect,
  log: () => {},
});

describe("cron advisory lock", () => {
  it("runs one tick under the lock and releases it afterwards", async () => {
    const server = fakeMysql();
    const lock = createCronLock(options(server));

    await expect(Effect.runPromise(lock.run(Effect.succeed("tick")))).resolves.toBe("tick");
    expect(server.locks.size).toBe(0);
    expect(server.released).toEqual(["test_cron"]);
    expect(server.ended).toEqual([1]);
  });

  it("lets a second instance skip while the first holds the tick", async () => {
    const server = fakeMysql();
    const leader = createCronLock(options(server));
    const follower = createCronLock(options(server));
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });

    const running = Effect.runPromise(
      leader.run(Effect.promise(() => gate).pipe(Effect.as("leader"))),
    );
    await Promise.resolve();
    const skipped = await Effect.runPromise(follower.run(Effect.succeed("follower")));

    expect(skipped).toBeUndefined();
    release();
    await expect(running).resolves.toBe("leader");
    expect(server.locks.size).toBe(0);
  });

  it("releases the lock and closes the connection when the tick fails", async () => {
    const server = fakeMysql();
    const lock = createCronLock(options(server));

    const exit = await Effect.runPromiseExit(lock.run(Effect.fail("boom")));

    expect(Exit.isFailure(exit)).toBe(true);
    expect(server.locks.size).toBe(0);
    expect(server.released).toEqual(["test_cron"]);
    expect(server.ended).toEqual([1]);
  });

  it("fails closed when the lock connection cannot be opened", async () => {
    const lock = createCronLock({
      databaseUrl: "mysql://user:pass@database.example.com/mattrax",
      origin: "https://mattrax.example.com",
      lockName: "test_cron",
      connect: async () => {
        throw Object.assign(new Error("offline"), { code: "ECONNREFUSED" });
      },
      log: () => {},
    });

    const exit = await Effect.runPromiseExit(lock.run(Effect.succeed("tick")));

    expect(Exit.isFailure(exit)).toBe(true);
  });

  it("destroys a hung release socket instead of wedging the tick", async () => {
    const server = fakeMysql({ releaseNever: true });
    const lock = createCronLock({
      ...options(server),
      timeouts: { release: "10 millis", end: "10 millis" },
    });

    await expect(Effect.runPromise(lock.run(Effect.succeed("tick")))).resolves.toBe("tick");
    expect(server.destroyed).toEqual([1]);
    expect(server.locks.size).toBe(0);
  });

  it("destroys a hung connection end instead of wedging shutdown", async () => {
    const server = fakeMysql({ endNever: true });
    const lock = createCronLock({ ...options(server), timeouts: { end: "10 millis" } });

    await expect(Effect.runPromise(lock.run(Effect.succeed("tick")))).resolves.toBe("tick");
    expect(server.destroyed).toEqual([1]);
    expect(server.locks.size).toBe(0);
  });

  it("bounds a hung connection attempt", async () => {
    const lock = createCronLock({
      databaseUrl: "mysql://user:pass@database.example.com/mattrax",
      origin: "https://mattrax.example.com",
      lockName: "test_cron",
      connect: () => new Promise(() => {}),
      timeouts: { connect: "10 millis" },
      log: () => {},
    });

    const exit = await Effect.runPromiseExit(lock.run(Effect.succeed("tick")));

    expect(Exit.isFailure(exit)).toBe(true);
  });

  it("releases and ends the connection when the tick is interrupted", async () => {
    const server = fakeMysql();
    const lock = createCronLock(options(server));
    const fiber = Effect.runFork(lock.run(Effect.never));

    await server.acquired;
    await Effect.runPromise(Fiber.interrupt(fiber));

    expect(server.locks.size).toBe(0);
    // Closing the session is sufficient for MySQL to release the advisory lock;
    // the interrupt path may not have reached RELEASE_LOCK.
    expect(server.ended).toEqual([1]);
    expect(server.destroyed).toEqual([]);
  });

  it("derives a stable lock name per database and origin", () => {
    const first = cronLockName(
      "mysql://user:pass@database.example.com/mattrax",
      "https://mattrax.example.com",
    );
    const same = cronLockName(
      "mysql://other:secret@other.example.com/mattrax",
      "https://mattrax.example.com",
    );
    const otherOrigin = cronLockName(
      "mysql://user:pass@database.example.com/mattrax",
      "https://staging.example.com",
    );
    const otherDatabase = cronLockName(
      "mysql://user:pass@database.example.com/other",
      "https://mattrax.example.com",
    );

    expect(first).toBe(same);
    expect(first).not.toBe(otherOrigin);
    expect(first).not.toBe(otherDatabase);
    expect(first.length).toBeLessThanOrEqual(64);
    expect(first).toMatch(/^mattrax_cron_[0-9a-f]{24}$/);
  });
});
