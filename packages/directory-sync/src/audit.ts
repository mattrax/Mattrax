import { AuditId } from "@mattrax/crypto";
import { Effect, Schema } from "effect";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";

/**
 * Record background directory-sync work in the tenant audit log.
 *
 * Scheduled runs have no request account, so the row is attributed to the
 * system sentinel. The write is best-effort: the reconciliation transaction
 * has already committed the access change, and failing the sweep because the
 * audit insert failed would leave the sync state reporting a run that did
 * happen as an error. The warning still leaves a trace in structured logs.
 *
 * Deliberately narrow rather than importing `writeSystemAudit` from
 * `@mattrax/mdm-core`: that package carries the device protocol stack and is
 * not a directory-sync dependency. Keep the actor fields in step with
 * `writeSystemAudit` in `packages/mdm-core/src/audit.ts`.
 */
export const recordDirectorySyncAudit = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly action: string;
  readonly targetType: string;
  readonly targetId?: string | null;
  readonly metadata?: Schema.Json;
  readonly at: Date;
}): Effect.Effect<void> =>
  Effect.gen(function* () {
    yield* input.db.insert(schema.auditLog).values({
      id: AuditId.make(),
      organizationId: input.organizationId,
      actorAccountId: null,
      actorEmail: "system",
      actorType: "system",
      category: "system",
      action: input.action,
      targetType: input.targetType,
      targetId: input.targetId ?? null,
      metadata: input.metadata ?? null,
      createdAt: input.at,
    });
  }).pipe(
    // `Effect.catch` would only cover typed failures; an insert defect must
    // not turn a completed reconciliation into a failed sweep either.
    Effect.catchCause((cause) =>
      Effect.logWarning("Failed to write directory sync audit entry", input.action, cause),
    ),
  );
