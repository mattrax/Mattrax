import { createHash } from "node:crypto";
import { Effect } from "effect";
import mysql from "mysql2/promise";
import { databaseConfigFromUrl, mysqlConnectionOptions } from "@mattrax/cloud-services";

/**
 * A MySQL advisory lock around one scheduled tick.
 *
 * Railway restarts a container on deploy and can run more than one replica if
 * an operator scales it. Both would otherwise fire the same daily/hourly cron.
 * `GET_LOCK` is session-scoped: the connection that acquires it releases it on
 * RELEASE_LOCK or when the socket closes, which also covers a crash.
 *
 * The lock is acquired per tick rather than held for the process lifetime, so a
 * leader can reboot without a follower waiting for a connection timeout. A
 * failed lock query fails the tick (and is logged by the scheduler) instead of
 * running the jobs without the single-instance guarantee.
 */

export interface CronLockConnection {
  query<T extends unknown[] = unknown[]>(
    sql: string,
    values?: Array<unknown>,
  ): Promise<[T, unknown]>;
  end(): Promise<void>;
}

export type CronLockOptions = {
  readonly databaseUrl: string;
  readonly origin: string;
  readonly connect?: () => Promise<CronLockConnection>;
  readonly lockName?: string;
  readonly log?: (message: string) => void;
};

const connectMysql = (databaseUrl: string) => async (): Promise<CronLockConnection> =>
  mysql.createConnection({
    ...mysqlConnectionOptions(databaseConfigFromUrl(databaseUrl)),
    multipleStatements: false,
    timezone: "Z",
  });

/**
 * One lock per deployment, not per MySQL server: two independent installs that
 * share a database server must not skip each other's maintenance. The database
 * name and canonical origin are hashed together to stay within MySQL's 64-byte
 * lock-name limit without leaking either value into the name.
 */
export const cronLockName = (databaseUrl: string, origin: string): string => {
  const { database } = databaseConfigFromUrl(databaseUrl);
  const digest = createHash("sha256").update(`${database}\0${origin}`).digest("hex");

  return `mattrax_cron_${digest.slice(0, 24)}`;
};

export type CronLock = {
  readonly lockName: string;
  /**
   * Run `effect` only when this process wins the advisory lock. Returns
   * `undefined` when another instance holds it.
   */
  readonly run: <A, E, R>(
    effect: Effect.Effect<A, E, R>,
  ) => Effect.Effect<A | undefined, unknown, R>;
};

export const createCronLock = ({
  databaseUrl,
  origin,
  connect = connectMysql(databaseUrl),
  lockName = cronLockName(databaseUrl, origin),
  log = console.log,
}: CronLockOptions): CronLock => {
  const run = <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A | undefined, unknown, R> =>
    Effect.scoped(
      Effect.gen(function* () {
        const connection = yield* Effect.acquireRelease(
          Effect.tryPromise({
            try: () => connect(),
            catch: (cause) => cause,
          }),
          (connection) =>
            Effect.tryPromise(() => connection.end()).pipe(
              Effect.catchCause(() => Effect.void),
              Effect.orDie,
            ),
          { interruptible: true },
        );

        const [rows] = yield* Effect.tryPromise({
          try: () =>
            connection.query<Array<{ acquired: number | string | null }>>(
              "SELECT GET_LOCK(?, 0) AS acquired",
              [lockName],
            ),
          catch: (cause) => cause,
        });

        if (Number(rows[0]?.acquired) !== 1) {
          log("mattrax self-host: cron tick skipped; another instance holds the lock");

          return undefined;
        }

        const release = Effect.tryPromise({
          try: () => connection.query("SELECT RELEASE_LOCK(?)", [lockName]),
          catch: (cause) => cause,
        }).pipe(
          Effect.asVoid,
          Effect.catchCause(() =>
            Effect.sync(() => log("mattrax self-host: could not release the cron lock")),
          ),
        );

        return yield* Effect.ensuring(effect, release);
      }),
    );

  return { lockName, run };
};
