import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { drainEmailOutbox, purgeEmailOutbox } from "../../Mail/emailOutbox.ts";
import type { EmailTransport } from "@mattrax/email";

export type EmailOutboxSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Transport for the transactional-email outbox. Omit it (or pass `null`) to
   * leave queued mail untouched, which is what a deployment without a mailer
   * wants; the rows stay pending until a transport exists.
   */
  readonly email?: EmailTransport | null;
  /** Maximum outbox deliveries in flight. Defaults to 4. */
  readonly emailOutboxConcurrency?: number;
  /** Attempts before an outbox row is permanently failed. Defaults to 5. */
  readonly emailOutboxMaxAttempts?: number;
};

export type EmailOutboxSweepResult = {
  /** Transactional emails delivered by the outbox drain this run. */
  readonly emailOutboxSent: number;
  /** Rows rescheduled after a provider failure. */
  readonly emailOutboxRetried: number;
  /** Rows that exhausted their attempts and are now permanently failed. */
  readonly emailOutboxFailed: number;
  /** Delivered/failed outbox rows deleted by retention. */
  readonly purgedEmailOutbox: number;
};

/**
 * Drain the transactional-email outbox. Queued invitations, verification codes
 * and alerts are retried here with exponential backoff; a row that exhausts its
 * attempts is marked failed and written to the tenant (or account) audit
 * stream. Without a transport the rows stay pending, so enabling a mailer later
 * delivers them.
 */
export const runEmailOutboxSweep = (
  options: EmailOutboxSweepOptions = {},
): Effect.Effect<EmailOutboxSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      emailOutboxSent: 0,
      emailOutboxRetried: 0,
      emailOutboxFailed: 0,
      purgedEmailOutbox: 0,
    };

    if (!options.email) return result;

    const outbox = yield* drainEmailOutbox({
      db,
      email: options.email,
      now,
      concurrency: options.emailOutboxConcurrency,
      maxAttempts: options.emailOutboxMaxAttempts,
    });

    result.emailOutboxSent = outbox.sent;
    result.emailOutboxRetried = outbox.retried;
    result.emailOutboxFailed = outbox.failed;
    result.purgedEmailOutbox = yield* purgeEmailOutbox(db, { now });

    return result;
  });
