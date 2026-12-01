import { Effect } from "effect";
import { R2 } from "@mattrax/enterprise-core";
import { artifactManifestKey, artifactPrefix } from "./artifact.ts";
import { TENANT_IMPORT_MAX_BYTES } from "@mattrax/enterprise-domain";
import { enqueueTenantJob, updateTenantJobStep } from "./jobs.ts";
import type { TenantJobRow } from "./jobs.ts";
import { initialExportWriteState, writeExportStep } from "./tenantExportWriter.ts";
import type { ExportWriteState } from "./tenantExportWriter.ts";
import { exportTotals } from "./tenantExportStream.ts";
import type { EnterpriseDb } from "../schema.ts";

export type TenantExportJobInput = {
  readonly includeAudit?: boolean;
};

export type TenantExportJobResult = {
  readonly artifactKey: string;
  readonly filename: string;
  readonly bytes: number;
};

/** Queue a plain tenant export. The UI polls the job, then downloads the artifact. */
export const enqueueTenantExport = (
  db: EnterpriseDb,
  organizationId: string,
  options: {
    readonly includeAudit?: boolean;
    readonly requestedByAccountId?: string | null;
    readonly now?: Date;
  } = {},
): Effect.Effect<{ jobId: string }, unknown> =>
  Effect.gen(function* () {
    const job = yield* enqueueTenantJob(db, {
      organizationId,
      kind: "export",
      input: { includeAudit: options.includeAudit === true },
      requestedByAccountId: options.requestedByAccountId ?? null,
      ...(options.now === undefined ? {} : { now: options.now }),
    });

    return { jobId: job.id };
  });

export const runTenantExportJob = (
  db: EnterpriseDb,
  job: TenantJobRow,
  now: Date,
): Effect.Effect<TenantExportJobResult, unknown, R2> =>
  Effect.gen(function* () {
    const organization = yield* db.query.organization.findFirst({
      where: { id: job.organizationId },
    });

    if (!organization) throw new Error("Tenant not found");

    const input = (job.input ?? {}) as TenantExportJobInput;
    const options = { includeAudit: input.includeAudit === true };
    const r2 = yield* R2;
    const prefix = artifactPrefix(organization.id, job.id);
    const state =
      ((job.cursor as { readonly state?: { readonly export?: ExportWriteState } } | null)?.state
        ?.export as ExportWriteState | undefined) ??
      initialExportWriteState(organization, job.createdAt);
    const totals = yield* exportTotals(db, organization.id, options);

    let current = state;

    for (;;) {
      const step = yield* writeExportStep(
        db,
        organization,
        options,
        r2,
        prefix,
        current,
        now,
        TENANT_IMPORT_MAX_BYTES,
      );
      current = step.state;

      yield* updateTenantJobStep(
        db,
        job,
        {
          phase: "export",
          parts: current.parts,
          bytes: current.bytes,
          state: { export: current },
        },
        { phase: current.section, processed: current.processed, total: totals.total },
        now,
      );

      if (step.done) break;
    }

    return {
      artifactKey: artifactManifestKey(prefix),
      filename: current.filename,
      bytes: current.bytes,
    };
  });
