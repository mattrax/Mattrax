import { createHash } from "node:crypto";
import { Duration, Effect, Option } from "effect";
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
 * leader can reboot without a follower waiting for a connection timeout. Every
 * socket operation is bounded: a hung MySQL connection is destroyed instead of
 * wedging the scheduler or the shutdown path.
 */

export interface CronLockConnection {
  query<T extends unknown[] = unknown[]>(
    sql: string,
    values?: Array<unknown>,
  ): Promise<[T, unknown]>;
  end(): Promise<void>;
  /** Force-close the socket when a graceful operation times out. */
  destroy?(): void;
}

export type CronLockTimeouts = {
  readonly connect?: Duration.Input;
  readonly query?: Duration.Input;
  readonly release?: Duration.Input;
  readonly end?: Duration.Input;
};

export type CronLockOptions = {
  readonly databaseUrl: string;
  readonly origin: string;
  readonly connect?: () => Promise<CronLockConnection>;
  readonly lockName?: string;
  readonly timeouts?: CronLockTimeouts;
  readonly log?: (message: string) => void;
};

const DEFAULT_TIMEOUTS = {
  connect: "5 seconds",
  query: "5 seconds",
  release: "2 seconds",
  end: "2 seconds",
} satisfies Required<CronLockTimeouts>;

const connectMysql = (databaseUrl: string) => async (): Promise<CronLockConnection> =>
  mysql.createConnection({
    ...mysqlConnectionOptions(databaseConfigFromUrl(databaseUrl)),
    // Bound the driver's own TCP connect; the Effect timeout below is the
    // outer guard and this keeps a late resolve from creating an orphan.
    connectTimeout: 5_000,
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

const destroyConnection = (connection: CronLockConnection): Effect.Effect<void> =>
  Effect.sync(() => {
    try {
      connection.destroy?.();
    } catch {
      // The socket may already be gone. A second close must not fail shutdown.
    }
  });

const closeConnection = (
  connection: CronLockConnection,
  timeout: Duration.Input,
): Effect.Effect<void> =>
  Effect.gen(function* () {
    const ended = yield* Effect.tryPromise({
      try: () => connection.end(),
      catch: (cause) => cause,
    }).pipe(
      Effect.timeoutOption(timeout),
      Effect.catchCause(() => Effect.succeedNone),
    );

    if (Option.isNone(ended)) yield* destroyConnection(connection);
  });

export const createCronLock = ({
  databaseUrl,
  origin,
  connect = connectMysql(databaseUrl),
  lockName = cronLockName(databaseUrl, origin),
  timeouts = {},
  log = console.log,
}: CronLockOptions): CronLock => {
  const limits = { ...DEFAULT_TIMEOUTS, ...timeouts };

  const run = <A, E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A | undefined, unknown, R> =>
    Effect.scoped(
      Effect.gen(function* () {
        // The acquire is uninterruptible so an interrupt cannot lose a
        // connection between the successful connect() and finalizer
        // registration. The explicit timeout bounds a hung socket.
        const connection = yield* Effect.acquireRelease(
          Effect.tryPromise({
            try: () => connect(),
            catch: (cause) => cause,
          }).pipe(
            Effect.timeoutOrElse({
              duration: limits.connect,
              orElse: () => Effect.fail(new Error("cron lock database connection timed out")),
            }),
          ),
          (connection) => closeConnection(connection, limits.end),
          { interruptible: false },
        );

        const [rows] = yield* Effect.tryPromise({
          try: () =>
            connection.query<Array<{ acquired: number | string | null }>>(
              "SELECT GET_LOCK(?, 0) AS acquired",
              [lockName],
            ),
          catch: (cause) => cause,
        }).pipe(
          Effect.timeoutOrElse({
            duration: limits.query,
            orElse: () => Effect.fail(new Error("cron lock query timed out")),
          }),
        );

        if (Number(rows[0]?.acquired) !== 1) {
          log("mattrax self-host: cron tick skipped; another instance holds the lock");

          return undefined;
        }

        const release = Effect.gen(function* () {
          const released = yield* Effect.tryPromise({
            try: () => connection.query("SELECT RELEASE_LOCK(?)", [lockName]),
            catch: (cause) => cause,
          }).pipe(
            Effect.timeoutOption(limits.release),
            Effect.catchCause(() => Effect.succeedNone),
          );

          if (Option.isNone(released)) {
            log("mattrax self-host: cron lock release timed out; closing the connection");
            yield* destroyConnection(connection);
          }
        }).pipe(Effect.uninterruptible);

        return yield* Effect.ensuring(effect, release);
      }),
    );

  return { lockName, run };
};
