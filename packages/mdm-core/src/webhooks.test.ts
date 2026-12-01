import { Cause, Duration, Effect, Exit, Option, Schedule } from "effect";
import { describe, expect, it } from "vitest";
import { WEBHOOK_RETRY_BASE_DELAY_MS, webhookRetrySchedule } from "./webhooks.js";

type Step = (
  now: number,
  input: unknown,
) => Effect.Effect<[Duration.Duration, Duration.Duration], unknown>;

const stepOf = async (attempts: number, baseDelayMs: number): Promise<Step> =>
  (await Effect.runPromise(Schedule.toStep(webhookRetrySchedule(attempts, baseDelayMs)))) as Step;

const delayOf = (step: Step) =>
  Effect.runPromise(step(0, undefined)).then(([, delay]) => Duration.toMillis(delay));

const isDone = (exit: Exit.Exit<unknown, unknown>): boolean => {
  if (!Exit.isFailure(exit)) return false;

  const error = Cause.findErrorOption(exit.cause);

  return Option.isSome(error) && Cause.isDone(error.value);
};

describe("webhook retry schedule", () => {
  it("waits a jittered base delay before the first retry", async () => {
    const step = await stepOf(2, 1_000);
    const delay = await delayOf(step);

    expect(delay).toBeGreaterThanOrEqual(800);
    expect(delay).toBeLessThanOrEqual(1_200);
  });

  it("doubles the delay for the second retry", async () => {
    const step = await stepOf(3, 1_000);

    const first = await delayOf(step);
    const second = await delayOf(step);

    expect(first).toBeGreaterThanOrEqual(800);
    expect(first).toBeLessThanOrEqual(1_200);
    expect(second).toBeGreaterThanOrEqual(1_600);
    expect(second).toBeLessThanOrEqual(2_400);
  });

  it("stops after the configured attempts", async () => {
    const step = await stepOf(2, 100);

    await delayOf(step);

    const done = await Effect.runPromise(Effect.exit(step(0, undefined)));

    expect(isDone(done)).toBe(true);
  });

  it("does not schedule a retry when only one attempt is allowed", async () => {
    const step = await stepOf(1, 100);

    const done = await Effect.runPromise(Effect.exit(step(0, undefined)));

    expect(isDone(done)).toBe(true);
  });

  it("defaults to a non-zero base delay", () => {
    expect(WEBHOOK_RETRY_BASE_DELAY_MS).toBeGreaterThan(0);
  });
});
