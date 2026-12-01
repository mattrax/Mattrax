import { Cause, Clock, Duration, Effect, Fiber, FiberSet, Schedule } from "effect";
import { makeFiberSet } from "./backgroundTasks.js";

/**
 * The Cloudflare deployment gets its cron triggers from the platform. A
 * container has no scheduler, so the host has to provide one. Expressions are
 * the same five-field syntax the Worker config declares.
 */
interface CronField {
  name: string;
  min: number;
  max: number;
}

const FIELDS: readonly CronField[] = [
  { name: "minute", min: 0, max: 59 },
  { name: "hour", min: 0, max: 23 },
  { name: "day of month", min: 1, max: 31 },
  { name: "month", min: 1, max: 12 },
  { name: "day of week", min: 0, max: 6 },
];

const parseNumber = (value: string, field: CronField): number => {
  if (!/^\d+$/.test(value)) throw new Error(`invalid ${field.name} value "${value}"`);

  const number = Number(value);

  if (number < field.min || number > field.max)
    throw new Error(`${field.name} value ${number} is outside ${field.min}-${field.max}`);

  return number;
};

const parseField = (source: string, field: CronField): Set<number> => {
  const values = new Set<number>();

  for (const item of source.split(",")) {
    const [range, stepSource] = item.split("/");
    const step = stepSource === undefined ? 1 : parseNumber(stepSource, field);

    if (step === 0) throw new Error(`${field.name} step must be greater than zero`);

    let start: number;
    let end: number;

    if (range === "*") {
      start = field.min;
      end = field.max;
    } else if (range.includes("-")) {
      const [from, to] = range.split("-");

      start = parseNumber(from, field);
      end = parseNumber(to, field);
    } else {
      start = parseNumber(range, field);
      end = start;
    }

    for (let value = start; value <= end; value += step) values.add(value);
  }

  return values;
};

/** Returns a predicate over a local `Date`. */
export const parseCron = (expression: string): ((date: Date) => boolean) => {
  const fields = expression.trim().split(/\s+/);

  if (fields.length !== 5) throw new Error(`cron "${expression}" must have five fields`);

  const sets = fields.map((source, index) => parseField(source, FIELDS[index]));
  const [minutes, hours, daysOfMonth, months, daysOfWeek] = sets;
  // Standard cron: when both day fields are restricted either may match.
  const dayRestricted = !fields[2].startsWith("*") && !fields[4].startsWith("*");

  return (date: Date) => {
    // Cloudflare evaluates cron expressions in UTC, so a container must too:
    // local-time accessors drift by the host offset and on DST changes.
    if (!minutes.has(date.getUTCMinutes())) return false;

    if (!hours.has(date.getUTCHours())) return false;

    if (!months.has(date.getUTCMonth() + 1)) return false;

    // JavaScript counts Sunday as 0, matching cron; some crons use 7 instead.
    const weekDay = date.getUTCDay() % 7;
    const domMatches = daysOfMonth.has(date.getUTCDate());
    const dowMatches = daysOfWeek.has(weekDay);

    return dayRestricted ? domMatches || dowMatches : domMatches && dowMatches;
  };
};

interface CronSchedule {
  expression: string;
  matches: (date: Date) => boolean;
}

/** How often a matching minute is checked for. */
export const CRON_TICK_INTERVAL_MS = 15_000;

/**
 * The live clock, except its sleeps do not hold the process open. The previous
 * implementation used an unref'd `setInterval`; a timer that keeps Node alive
 * would change shutdown behaviour for hosts that only run the scheduler.
 */
const unrefClock = (live: Clock.Clock): Clock.Clock => ({
  currentTimeMillis: live.currentTimeMillis,
  currentTimeMillisUnsafe: () => live.currentTimeMillisUnsafe(),
  currentTimeNanos: live.currentTimeNanos,
  currentTimeNanosUnsafe: () => live.currentTimeNanosUnsafe(),
  monotonicTimeNanos: live.monotonicTimeNanos,
  monotonicTimeNanosUnsafe: () => live.monotonicTimeNanosUnsafe(),
  sleep: (duration) =>
    Effect.callback<void>((resume) => {
      const millis = Duration.toMillis(duration);

      if (!(millis > 0)) {
        resume(Effect.void);

        return;
      }

      const handle = setTimeout(() => resume(Effect.void), millis);
      (handle as { unref?: () => void }).unref?.();

      return Effect.sync(() => clearTimeout(handle));
    }),
});

export interface CronSchedulerOptions {
  expressions: readonly string[];
  trigger: (expression: string) => Effect.Effect<void, unknown>;
  log?: (message: string) => void;
}

export type CronSchedulerStop = (() => void) & {
  /** Wait for an in-flight tick, including the work registered by its trigger. */
  readonly idle: () => Effect.Effect<void>;
};

export const startCronScheduler = ({
  expressions,
  trigger,
  log = console.log,
}: CronSchedulerOptions): CronSchedulerStop => {
  const schedules: CronSchedule[] = [];

  for (const expression of expressions) {
    try {
      schedules.push({ expression, matches: parseCron(expression) });
    } catch (error) {
      console.error(
        `mattrax self-host: ignoring cron "${expression}"`,
        error instanceof Error ? error.message : error,
      );
    }
  }

  if (schedules.length === 0) return Object.assign(() => {}, { idle: () => Effect.void });

  // The set owns each tick, so stopping the ticker never interrupts work that
  // is already running; shutdown drains it before the process exits.
  const ticks = makeFiberSet();
  let lastMinute: string | undefined;
  let stopped = false;

  const runTick = (at: Date): Effect.Effect<void, unknown> =>
    Effect.gen(function* () {
      for (const schedule of schedules) {
        if (!schedule.matches(at)) continue;

        log(`mattrax self-host: running cron ${schedule.expression}`);

        yield* trigger(schedule.expression).pipe(
          Effect.catchCauseIf(
            (cause) => !Cause.hasInterrupts(cause),
            (cause) =>
              Effect.sync(() =>
                console.error(
                  `mattrax self-host: cron ${schedule.expression} failed`,
                  Cause.squash(cause),
                ),
              ),
          ),
        );
      }
    });

  const tick = Effect.gen(function* () {
    if (stopped) return;

    const at = new Date();
    const minute = at.toISOString().slice(0, 16);

    // The overlap guard: a tick that is still running keeps the next minute's
    // start from doubling the work.
    if (minute === lastMinute) return;
    if ((yield* FiberSet.size(ticks)) > 0) return;

    // stop() can run while the size check suspends this fiber; never register
    // a tick after the scheduler has been stopped.
    if (stopped) return;

    lastMinute = minute;
    yield* FiberSet.run(
      ticks,
      Effect.suspend(() => runTick(at)),
    );
  });

  // A spaced schedule replaces setInterval; the initial sleep keeps the first
  // check one interval away instead of firing at process start. The unref'd
  // clock keeps the cadence without holding the Node event loop open.
  const ticker = Effect.runFork(
    Clock.clockWith((live) =>
      Effect.gen(function* () {
        yield* Effect.sleep(CRON_TICK_INTERVAL_MS);
        yield* Effect.repeat(tick, Schedule.spaced(CRON_TICK_INTERVAL_MS));
      }).pipe(Effect.provideService(Clock.Clock, unrefClock(live))),
    ),
  );

  const stop = (): void => {
    // Synchronous, so a tick that is about to start observes it immediately.
    stopped = true;
    void Effect.runPromise(Fiber.interrupt(ticker));
  };

  return Object.assign(stop, {
    idle: () =>
      Effect.gen(function* () {
        // Wait for the interrupted ticker so a tick that was already starting
        // is registered in the set before it is sampled.
        if (stopped) yield* Effect.exit(Fiber.join(ticker));
        yield* FiberSet.awaitEmpty(ticks);
      }),
  });
};
