import { AccountId, DeploymentId } from "@mattrax/crypto";
import { Schema } from "effect";
import { WebhookDeliveryStatus } from "./webhooks.js";

/**
 * Request headers as a plain record.
 *
 * Node adapters and tests provide this shape while the platform provides a
 * `Headers` instance. Keeping one alias means the auth, precondition and audit
 * layers cannot drift on whether a header value may be repeated.
 */
export type HeaderRecord = Readonly<Record<string, string | string[] | undefined>>;

export const DuplicateRequest = Schema.Struct({ name: Schema.optional(Schema.String) });

export const IdsRequest = Schema.Array(Schema.String);

export const IdResponse = Schema.Struct({ id: Schema.String });

export const NoContent = Schema.Void;

export const BulkOperationResult = Schema.Struct({
  deleted: Schema.Array(Schema.String),
  failed: Schema.Array(Schema.Struct({ id: Schema.String, reason: Schema.String })),
});

/**
 * Per-row outcome for a bulk update. `updated` contains every requested id the
 * server accepted, including rows that already held the desired value, so a
 * retry is idempotent from the caller's point of view.
 */
export const BulkUpdateResult = Schema.Struct({
  updated: Schema.Array(Schema.String),
  failed: Schema.Array(Schema.Struct({ id: Schema.String, reason: Schema.String })),
});

export type BulkUpdateResult = typeof BulkUpdateResult.Type;

/** Upper bound for one bulk member request; the dashboard selects client-side. */
export const BULK_MEMBER_LIMIT = 500;

export const PolicyDeploymentInfo = Schema.Struct({
  id: DeploymentId.schema,
  version: Schema.Number,
  createdAt: Schema.String,
  createdByAccountId: Schema.optional(Schema.NullOr(AccountId.schema)),
});

export const PolicyDeploymentsResponse = Schema.Struct({
  deployments: Schema.Array(PolicyDeploymentInfo),
});

/** A tenant member returned by the command palette's cross-entity search. */

export const WebhookDeliveryQuery = Schema.Struct({
  event: Schema.optional(Schema.String),
  status: Schema.optional(WebhookDeliveryStatus),
  limit: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 100 }))),
  cursor: Schema.optional(Schema.String),
});

export type WebhookDeliveryQuery = typeof WebhookDeliveryQuery.Type;
