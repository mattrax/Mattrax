type TimerSchedule = (run: () => void, delay: number) => () => void;

export type AnalyticsQueueFailureReason =
  | "send_failed"
  | "queue_full"
  | "beacon_rejected"
  | "http_status"
  | "timeout"
  | "truncated";

export type AnalyticsQueueErrorOptions = {
  readonly cause?: unknown;
  readonly status?: number;
  /** Retry the same batch after backoff. Terminal failures are dropped. */
  readonly retryable?: boolean;
  /** Ask the queue to split this batch and retry its halves. */
  readonly splitBatches?: boolean;
};

/** A best-effort analytics batch could not be delivered. */
export class AnalyticsQueueError extends Error {
  readonly _tag = "AnalyticsQueueError";
  readonly status: number | undefined;
  readonly retryable: boolean;
  readonly splitBatches: boolean;

  constructor(
    readonly reason: AnalyticsQueueFailureReason,
    message: string,
    options: AnalyticsQueueErrorOptions = {},
  ) {
    super(message, options.cause === undefined ? undefined : { cause: options.cause });
    this.name = "AnalyticsQueueError";
    this.status = options.status;
    this.retryable = options.retryable ?? true;
    this.splitBatches = options.splitBatches ?? false;
  }
}

const deliveryFailure = (cause: unknown): AnalyticsQueueError =>
  cause instanceof AnalyticsQueueError
    ? cause
    : new AnalyticsQueueError("send_failed", "Analytics delivery failed", { cause });

export type AnalyticsQueueOptions<T> = {
  readonly delay: number;
  readonly send: (batch: ReadonlyArray<T>) => Promise<void>;
  /** Drop the newest queued events beyond this depth. Defaults to 100. */
  readonly maxPending?: number;
  /** Cap for exponential retry backoff. Defaults to 60 seconds. */
  readonly maxRetryDelay?: number;
  /** Observe typed delivery failures instead of only retrying them. */
  readonly onError?: (error: AnalyticsQueueError) => void;
  /** Injection seam for tests; production uses the browser timer. */
  readonly schedule?: TimerSchedule;
};

export type AnalyticsStorageQueueOptions<T> = {
  readonly delay: number;
  readonly persist: (value: T) => void;
  /** Injection seam for tests; production uses the browser timer. */
  readonly schedule?: TimerSchedule;
};

/** Coalesce frequent snapshots into one write of the latest value per window. */
export class AnalyticsStorageQueue<T> {
  private pending: T | undefined;
  private hasPending = false;
  private cancelTimer: (() => void) | undefined;
  private disposed = false;
  private readonly delay: number;
  private readonly persist: (value: T) => void;
  private readonly schedule: TimerSchedule;

  constructor(options: AnalyticsStorageQueueOptions<T>) {
    this.delay = options.delay;
    this.persist = options.persist;
    this.schedule =
      options.schedule ??
      ((run, delay) => {
        const timer = setTimeout(run, delay);

        return () => clearTimeout(timer);
      });
  }

  set(value: T): void {
    if (this.disposed) return;
    this.pending = value;
    this.hasPending = true;

    if (this.cancelTimer) return;
    this.cancelTimer = this.schedule(() => {
      this.cancelTimer = undefined;
      this.flush();
    }, this.delay);
  }

  flush = (): void => {
    this.clearTimer();

    if (!this.hasPending) return;

    const value = this.pending as T;
    this.pending = undefined;
    this.hasPending = false;
    this.persist(value);
  };

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.flush();
  }

  private clearTimer(): void {
    this.cancelTimer?.();
    this.cancelTimer = undefined;
  }
}

/** Owns one analytics queue, its debounce timer and at most one in-flight send. */
export class AnalyticsQueue<T> {
  private pending: T[] = [];
  private cancelTimer: (() => void) | undefined;
  private inFlight: Promise<void> | undefined;
  private disposed = false;
  private failures = 0;
  /** Send at most this many events next, so an oversized batch splits. */
  private nextBatchSize: number | undefined;
  private readonly delay: number;
  private readonly maxPending: number;
  private readonly maxRetryDelay: number;
  private readonly onError: ((error: AnalyticsQueueError) => void) | undefined;
  private readonly send: (batch: ReadonlyArray<T>) => Promise<void>;
  private readonly schedule: TimerSchedule;

  constructor(options: AnalyticsQueueOptions<T>) {
    this.delay = options.delay;
    this.maxPending =
      options.maxPending !== undefined &&
      Number.isFinite(options.maxPending) &&
      options.maxPending > 0
        ? Math.max(1, Math.trunc(options.maxPending))
        : 100;
    const requestedMaxRetryDelay = options.maxRetryDelay;
    this.maxRetryDelay =
      requestedMaxRetryDelay !== undefined &&
      Number.isFinite(requestedMaxRetryDelay) &&
      requestedMaxRetryDelay > 0
        ? Math.max(this.delay, Math.trunc(requestedMaxRetryDelay))
        : 60_000;
    this.onError = options.onError;
    this.send = options.send;
    this.schedule =
      options.schedule ??
      ((run, delay) => {
        const timer = setTimeout(run, delay);

        return () => clearTimeout(timer);
      });
  }

  get size(): number {
    return this.pending.length;
  }

  push(item: T): void {
    if (this.disposed) return;

    if (this.pending.length >= this.maxPending) {
      this.report(
        new AnalyticsQueueError(
          "queue_full",
          `Analytics queue is full (${this.maxPending}); dropped an event`,
          { retryable: false },
        ),
      );

      return;
    }

    this.pending.push(item);
    this.scheduleFlush();
  }

  flush = (): Promise<void> => this.flushWith(this.send);

  flushWith = (send: (batch: ReadonlyArray<T>) => Promise<void>): Promise<void> => {
    if (this.inFlight) return this.inFlight;
    if (this.disposed || this.pending.length === 0) return Promise.resolve();

    return this.startSend(send);
  };

  /**
   * Lifecycle delivery must not wait for a normal send that may still be in
   * flight while the document unloads. Drain only the currently pending batch
   * through the durable sender; the normal batch keeps its own retry path.
   */
  flushPendingWith = (send: (batch: ReadonlyArray<T>) => Promise<void>): Promise<void> => {
    if (this.disposed || this.pending.length === 0) return Promise.resolve();

    this.clearTimer();
    const batch = this.pending;
    this.pending = [];

    return send(batch).catch((error: unknown) => {
      this.handleFailure(batch, deliveryFailure(error));

      if (!this.disposed && !this.inFlight) this.scheduleFlush(this.retryDelay());
    });
  };

  private startSend(send: (batch: ReadonlyArray<T>) => Promise<void>): Promise<void> {
    this.clearTimer();
    const size = this.nextBatchSize;
    this.nextBatchSize = undefined;
    const batch =
      size !== undefined && this.pending.length > size
        ? this.pending.splice(0, size)
        : this.pending;

    if (batch === this.pending) this.pending = [];
    const attempt = send(batch).then(
      () => {
        this.failures = 0;
      },
      (error: unknown) => {
        // Analytics is best-effort, but a failure must not silently discard a
        // batch that is worth retrying or overlap the next attempt. Terminal
        // responses are dropped, oversized ones are split, and transient ones
        // back off exponentially within a bounded queue.
        this.handleFailure(batch, deliveryFailure(error));
      },
    );
    this.inFlight = attempt.finally(() => {
      this.inFlight = undefined;
      if (!this.disposed && this.pending.length > 0) this.scheduleFlush(this.retryDelay());
    });

    return this.inFlight;
  }

  dispose(): void {
    this.disposed = true;
    this.pending = [];
    this.clearTimer();
  }

  private report(error: AnalyticsQueueError): void {
    try {
      this.onError?.(error);
    } catch {
      // An observer must not break the queue.
    }
  }

  private handleFailure(batch: ReadonlyArray<T>, error: AnalyticsQueueError): void {
    this.report(error);

    if (!error.retryable) {
      this.failures = 0;

      return;
    }

    this.failures += 1;

    if (error.splitBatches && batch.length > 1) {
      // Retry the first half next, then the rest: the queue must not resend
      // the unchanged oversized batch.
      this.nextBatchSize = Math.ceil(batch.length / 2);
      this.requeue(batch);
    } else {
      this.requeue(batch);
    }
  }

  /** Put a failed batch back at the front without exceeding the bound. */
  private requeue(batch: ReadonlyArray<T>): void {
    this.pending.unshift(...batch);

    if (this.pending.length > this.maxPending) {
      const dropped = this.pending.length - this.maxPending;
      this.pending.length = this.maxPending;
      this.report(
        new AnalyticsQueueError(
          "truncated",
          `Analytics queue dropped ${dropped} event${dropped === 1 ? "" : "s"} after a retry`,
          { retryable: false },
        ),
      );
    }
  }

  private retryDelay(): number {
    if (this.failures <= 1) return this.delay;

    return Math.min(this.maxRetryDelay, this.delay * 2 ** Math.min(this.failures - 1, 10));
  }

  private clearTimer(): void {
    this.cancelTimer?.();
    this.cancelTimer = undefined;
  }

  private scheduleFlush(delay = this.delay): void {
    if (this.disposed || this.cancelTimer || this.inFlight) return;
    this.cancelTimer = this.schedule(() => {
      this.cancelTimer = undefined;
      void this.flush();
    }, delay);
  }
}
