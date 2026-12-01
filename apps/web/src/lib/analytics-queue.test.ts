import { describe, expect, it } from "vitest";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { AnalyticsQueue, AnalyticsQueueError, AnalyticsStorageQueue } from "./analytics-queue";

const controlledClock = () => {
  let run: (() => void) | undefined;
  const delays: number[] = [];
  const cancel = recorder();

  return {
    schedule: (next: () => void, delay: number) => {
      run = next;
      delays.push(delay);

      return cancel;
    },
    fire: () => run?.(),
    delays,
    cancel,
  };
};

describe("AnalyticsStorageQueue", () => {
  it("coalesces rapid snapshots into one write of the latest value", () => {
    const clock = controlledClock();
    const persist = recorder();
    const queue = new AnalyticsStorageQueue<number>({
      delay: 5_000,
      persist,
      schedule: clock.schedule,
    });

    queue.set(1);
    queue.set(2);
    queue.set(3);

    expect(persist).not.toHaveBeenCalled();
    expect(clock.cancel).not.toHaveBeenCalled();
    clock.fire();
    expect(persist).toHaveBeenCalledExactlyOnceWith(3);
  });

  it("flushes the latest snapshot on demand and starts a fresh window", () => {
    const clock = controlledClock();
    const persist = recorder();
    const queue = new AnalyticsStorageQueue<string>({
      delay: 5_000,
      persist,
      schedule: clock.schedule,
    });

    queue.set("first");
    queue.set("latest");
    queue.flush();
    queue.flush();

    expect(persist).toHaveBeenCalledExactlyOnceWith("latest");
    expect(clock.cancel).toHaveBeenCalledOnce();

    queue.set("next-window");
    clock.fire();
    expect(persist.mock.calls.map(([value]) => value)).toEqual(["latest", "next-window"]);
  });

  it("does not lose a pending snapshot when disposed", () => {
    const clock = controlledClock();
    const persist = recorder();
    const queue = new AnalyticsStorageQueue<number>({
      delay: 5_000,
      persist,
      schedule: clock.schedule,
    });

    queue.set(7);
    queue.dispose();
    queue.set(8);
    clock.fire();

    expect(persist).toHaveBeenCalledExactlyOnceWith(7);
  });
});

describe("AnalyticsQueue", () => {
  it("serializes flushes and schedules events queued during a send", async () => {
    const clock = controlledClock();
    let finish: (() => void) | undefined;
    const send = recorder(
      (_batch: ReadonlyArray<number>) =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    const queue = new AnalyticsQueue<number>({ delay: 100, send, schedule: clock.schedule });

    queue.push(1);
    clock.fire();
    queue.push(2);
    const first = queue.flush();
    const duplicate = queue.flush();

    expect(send).toHaveBeenCalledTimes(1);
    expect(duplicate).toBe(first);
    finish?.();
    await first;
    clock.fire();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send.mock.calls[1]?.[0]).toEqual([2]);
    finish?.();
    await queue.flush();
  });

  it("delivers a lifecycle batch while a normal send is in flight", async () => {
    const clock = controlledClock();
    let rejectNormal: ((error: Error) => void) | undefined;
    let firstSend = true;
    const send = recorder<[ReadonlyArray<string>], Promise<void>>(() => {
      if (firstSend) {
        firstSend = false;

        return new Promise<void>((_resolve, reject) => {
          rejectNormal = reject;
        });
      }

      return Promise.resolve(undefined);
    });
    const beacon = recorder<[ReadonlyArray<string>], Promise<void>>().mockResolvedValue(undefined);
    const queue = new AnalyticsQueue<string>({ delay: 100, send, schedule: clock.schedule });

    queue.push("normal");
    clock.fire();
    queue.push("pageleave");
    await queue.flushPendingWith(beacon);

    expect(beacon).toHaveBeenCalledExactlyOnceWith(["pageleave"]);
    expect(send).toHaveBeenCalledTimes(1);

    rejectNormal?.(new Error("offline during unload"));
    await Promise.resolve();
    await Promise.resolve();
    expect(queue.size).toBe(1);

    clock.fire();
    await Promise.resolve();
    expect(send.mock.calls[1]?.[0]).toEqual(["normal"]);
  });

  it("requeues a failed batch instead of dropping it", async () => {
    const clock = controlledClock();
    const send = recorder<[ReadonlyArray<string>], Promise<void>>()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValue(undefined);
    const queue = new AnalyticsQueue<string>({ delay: 100, send, schedule: clock.schedule });

    queue.push("pageview");
    clock.fire();
    await Promise.resolve();
    await Promise.resolve();
    expect(queue.size).toBe(1);

    clock.fire();
    await Promise.resolve();
    expect(send.mock.calls[1]?.[0]).toEqual(["pageview"]);
  });

  it("bounds pending events and reports a typed queue-full failure", () => {
    const clock = controlledClock();
    const failures: AnalyticsQueueError[] = [];
    const queue = new AnalyticsQueue<number>({
      delay: 100,
      send: async () => {},
      schedule: clock.schedule,
      maxPending: 2,
      onError: (error) => failures.push(error),
    });

    for (const value of [1, 2, 3]) queue.push(value);

    expect(queue.size).toBe(2);
    expect(failures).toHaveLength(1);
    expect(failures[0]).toBeInstanceOf(AnalyticsQueueError);
    expect(failures[0]?.reason).toBe("queue_full");
  });

  it("reports a typed send failure and keeps a failed retry bounded", async () => {
    const clock = controlledClock();
    const failures: AnalyticsQueueError[] = [];
    const send = recorder<[ReadonlyArray<string>], Promise<void>>().mockRejectedValue(
      new Error("offline"),
    );
    const queue = new AnalyticsQueue<string>({
      delay: 100,
      send,
      schedule: clock.schedule,
      maxPending: 2,
      onError: (error) => failures.push(error),
    });

    queue.push("first");
    clock.fire();
    await Promise.resolve();
    await Promise.resolve();

    expect(failures).toHaveLength(1);
    expect(failures[0]?.reason).toBe("send_failed");
    expect(queue.size).toBe(1);

    for (const value of ["second", "third"]) queue.push(value);
    expect(queue.size).toBe(2);
    expect(failures.map((error) => error.reason)).toEqual(["send_failed", "queue_full"]);

    clock.fire();
    await Promise.resolve();
    await Promise.resolve();
    // A permanently failing sender never grows the queue beyond its bound.
    expect(queue.size).toBeLessThanOrEqual(2);
  });

  it("reports how many events a failed retry truncates", async () => {
    const clock = controlledClock();
    const failures: AnalyticsQueueError[] = [];
    let rejectSend: ((error: Error) => void) | undefined;
    const send = recorder(
      (_batch: ReadonlyArray<string>) =>
        new Promise<void>((_resolve, reject) => {
          rejectSend = reject;
        }),
    );
    const queue = new AnalyticsQueue<string>({
      delay: 100,
      send,
      schedule: clock.schedule,
      maxPending: 3,
      onError: (error) => failures.push(error),
    });

    queue.push("first");
    clock.fire();
    for (const value of ["second", "third", "fourth"]) queue.push(value);

    rejectSend?.(new Error("offline"));
    await Promise.resolve();
    await Promise.resolve();

    expect(queue.size).toBe(3);
    const truncated = failures.find((error) => error.reason === "truncated");
    expect(truncated?.message).toContain("1 event");
  });

  it("drops a terminal batch instead of retrying it forever", async () => {
    const clock = controlledClock();
    const failures: AnalyticsQueueError[] = [];
    const send = recorder<[ReadonlyArray<string>], Promise<void>>().mockRejectedValue(
      new AnalyticsQueueError("http_status", "Analytics endpoint responded 401", {
        status: 401,
        retryable: false,
      }),
    );
    const queue = new AnalyticsQueue<string>({
      delay: 100,
      send,
      schedule: clock.schedule,
      onError: (error) => failures.push(error),
    });

    queue.push("unauthorised");
    clock.fire();
    await Promise.resolve();
    await Promise.resolve();

    expect(queue.size).toBe(0);
    expect(failures.map((error) => error.reason)).toEqual(["http_status"]);
  });

  it("backs off exponentially for transient failures", async () => {
    const clock = controlledClock();
    const send = recorder<[ReadonlyArray<string>], Promise<void>>().mockRejectedValue(
      new Error("offline"),
    );
    const queue = new AnalyticsQueue<string>({
      delay: 100,
      send,
      schedule: clock.schedule,
    });

    queue.push("pageview");
    clock.fire();
    await Promise.resolve();
    await Promise.resolve();
    expect(clock.delays.at(-1)).toBe(100);

    clock.fire();
    await Promise.resolve();
    await Promise.resolve();
    expect(clock.delays.at(-1)).toBe(200);
  });

  it("cancels its timer and discards pending work on dispose", () => {
    const clock = controlledClock();
    const queue = new AnalyticsQueue<number>({
      delay: 100,
      send: async () => {},
      schedule: clock.schedule,
    });

    queue.push(1);
    queue.dispose();
    clock.fire();

    expect(clock.cancel).toHaveBeenCalledOnce();
    expect(queue.size).toBe(0);
  });
});
