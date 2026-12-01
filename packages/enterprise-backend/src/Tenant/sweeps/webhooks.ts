import { Effect } from "effect";
import type { HttpClient } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import { pruneWebhookDeliveries, retryFailedWebhookDeliveries } from "@mattrax/mdm-core";
import type { WebhookDestinationPolicyService } from "@mattrax/mdm-core";

export type WebhookSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Webhook delivery rows older than this many days are deleted. Defaults to
   * 30. Set to `0` to keep delivery history indefinitely.
   */
  readonly webhookDeliveryRetentionDays?: number;
  /** Retry recent failed webhook deliveries. Defaults to true. */
  readonly webhookRetry?: boolean;
  /** Application secret needed to sign retried deliveries. */
  readonly webhookAuthSecret?: string;
  /** Resolved-address policy shared with the deployment's webhook delivery. */
  readonly webhookDestination?: WebhookDestinationPolicyService;
  /** Maximum recorded attempts for a retried delivery. Defaults to 3. */
  readonly webhookMaxAttempts?: number;
};

export type WebhookSweepResult = {
  /** Webhook delivery rows deleted by retention. */
  readonly purgedWebhookDeliveries: number;
  /** Failed webhook deliveries retried this run. */
  readonly webhookRetries: number;
  readonly webhookRetrySucceeded: number;
  readonly webhookRetryFailed: number;
};

/**
 * Webhook delivery retention and bounded retries. Retention runs even when no
 * signing secret is configured; retries are skipped without one.
 */
export const runWebhookSweep = (
  options: WebhookSweepOptions = {},
): Effect.Effect<WebhookSweepResult, unknown, Db | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const webhookDeliveryRetentionDays = options.webhookDeliveryRetentionDays ?? 30;
    const result = {
      purgedWebhookDeliveries: 0,
      webhookRetries: 0,
      webhookRetrySucceeded: 0,
      webhookRetryFailed: 0,
    };

    if (webhookDeliveryRetentionDays > 0)
      result.purgedWebhookDeliveries = yield* pruneWebhookDeliveries(db, {
        now,
        retentionDays: webhookDeliveryRetentionDays,
      });

    if (options.webhookRetry !== false && options.webhookAuthSecret) {
      const retried = yield* retryFailedWebhookDeliveries(db, {
        now,
        authSecret: options.webhookAuthSecret,
        destination: options.webhookDestination,
        maxAttempts: options.webhookMaxAttempts,
      });

      result.webhookRetries = retried.retried;
      result.webhookRetrySucceeded = retried.succeeded;
      result.webhookRetryFailed = retried.failed;
    }

    return result;
  });
