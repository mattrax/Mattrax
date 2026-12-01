import { JobId, TenantId } from "@mattrax/crypto";
import { Schema } from "effect";

/**
 * The durable background work a tenant can queue. Every kind is driven by one
 * `tenant_job` row: the row is the queue entry, the progress log and the
 * idempotency key for a resumed attempt.
 */
export const TENANT_JOB_KINDS = ["backup", "export", "restore", "cutover"] as const;

export const TenantJobKind = Schema.Literals(TENANT_JOB_KINDS);

export type TenantJobKind = typeof TenantJobKind.Type;

export const TENANT_JOB_STATUSES = [
  "queued",
  "running",
  "succeeded",
  "failed",
  "cancelled",
] as const;

export const TenantJobStatus = Schema.Literals(TENANT_JOB_STATUSES);

export type TenantJobStatus = typeof TenantJobStatus.Type;

/** Terminal statuses never move again without an explicit retry. */
export const TENANT_JOB_TERMINAL_STATUSES: ReadonlySet<TenantJobStatus> = new Set([
  "succeeded",
  "failed",
  "cancelled",
]);

/**
 * Phase/offset checkpoint. A runner may add kind-specific fields, but every
 * kind keeps the same shape so the sweep and status endpoint can read any job.
 */
export const TenantJobCursor = Schema.Struct({
  /** Stable name of the current step, for logs and the status payload. */
  phase: Schema.optional(Schema.String),
  /** Offset inside the current phase. */
  offset: Schema.optional(Schema.Number),
  /** Chunks already written to object storage. */
  parts: Schema.optional(Schema.Number),
  /** Bytes already written to object storage. */
  bytes: Schema.optional(Schema.Number),
  /** Kind-specific scratch values (ids, counts, flags). */
  state: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
});

export type TenantJobCursor = typeof TenantJobCursor.Type;

/**
 * Reporting payload. `total` is optional because some sweeps only learn the
 * workload as they go; the UI shows "N processed" until it is known.
 */
export const TenantJobProgress = Schema.Struct({
  phase: Schema.optional(Schema.String),
  processed: Schema.Number,
  total: Schema.optional(Schema.NullOr(Schema.Number)),
  updatedAt: Schema.optional(Schema.String),
});

export type TenantJobProgress = typeof TenantJobProgress.Type;

/**
 * One queued/running/finished job. `result` is the kind-specific success
 * summary (for example a restore count) and is only set for `succeeded`.
 */
export const TenantJobInfo = Schema.Struct({
  id: JobId.schema,
  tenantId: TenantId.schema,
  kind: TenantJobKind,
  status: TenantJobStatus,
  /** Number of failed attempts; interrupted claims do not consume this budget. */
  attempts: Schema.Number,
  progress: Schema.NullOr(TenantJobProgress),
  /** Truncated, secret-free failure description. */
  lastError: Schema.NullOr(Schema.String),
  /** True once the artifact object can be downloaded. */
  hasArtifact: Schema.Boolean,
  result: Schema.NullOr(Schema.Unknown),
  requestedByAccountId: Schema.NullOr(Schema.String),
  createdAt: Schema.String,
  startedAt: Schema.NullOr(Schema.String),
  completedAt: Schema.NullOr(Schema.String),
  updatedAt: Schema.String,
});

export type TenantJobInfo = typeof TenantJobInfo.Type;

export const TenantJobListQuery = Schema.Struct({
  /** Restrict to one kind (for example a settings page only cares about backups). */
  kind: Schema.optional(TenantJobKind),
  limit: Schema.optional(Schema.String),
});

export type TenantJobListQuery = typeof TenantJobListQuery.Type;

export const TenantJobListResponse = Schema.Struct({
  jobs: Schema.Array(TenantJobInfo),
});

export type TenantJobListResponse = typeof TenantJobListResponse.Type;

/** Confirmation returned by every endpoint that queues a job. */
export const TenantJobStarted = Schema.Struct({
  jobId: JobId.schema,
  kind: TenantJobKind,
  status: TenantJobStatus,
  /**
   * Tenant the job is scoped to. A cutover import into a new tenant returns
   * the new id, so the caller can poll the job before navigating there.
   */
  tenantId: Schema.optional(TenantId.schema),
});

export type TenantJobStarted = typeof TenantJobStarted.Type;
