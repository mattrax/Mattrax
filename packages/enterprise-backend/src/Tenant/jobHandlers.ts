import { Effect } from "effect";
import { R2 } from "@mattrax/enterprise-core";
import type { TenantJobHandlers } from "./jobs.ts";
import type { TenantJobRow } from "./jobs.ts";
import { runTenantBackupJob } from "./backup.ts";
import { runTenantExportJob } from "./tenantExportJob.ts";
import { runTenantRestoreJob } from "./tenantRestore.ts";
import { runTenantCutoverExportJob, runTenantCutoverImportJob } from "./cutoverJob.ts";
import type { EnterpriseDb } from "../schema.ts";

export type TenantJobHandlerOptions = {
  readonly authSecret?: string;
  readonly origin?: string;
  readonly deploymentId?: string;
};

/**
 * Dispatch table shared by the HTTP background delivery path and the
 * maintenance sweep. Both drive exactly the same handlers, so a job that
 * started in a request resumes identically after a crash.
 */
export const makeTenantJobHandlers = (
  db: EnterpriseDb,
  now: Date,
  options: TenantJobHandlerOptions = {},
): TenantJobHandlers => ({
  backup: (job) => runTenantBackupJob(db, job, now),
  export: (job) => runTenantExportJob(db, job, now),
  restore: (job) => runTenantRestoreJob(db, job, now),
  cutover: (job) => {
    const input = (job.input ?? {}) as { readonly action?: unknown };

    return input.action === "export"
      ? runTenantCutoverExportJob(db, job, now, options.authSecret)
      : runTenantCutoverImportJob(db, job, now, options.authSecret);
  },
});

/**
 * Remove the staged input of a finished job. Uploaded restore bundles and
 * cutover archives are durable inputs, not artifacts; keeping them after the
 * terminal result leaks tenant data into R2 indefinitely.
 */
export const cleanupTenantJobInputs = (
  job: TenantJobRow,
): Effect.Effect<void, never, R2> =>
  Effect.gen(function* () {
    const input = (job.input ?? {}) as {
      readonly source?: unknown;
      readonly inputKey?: unknown;
      readonly action?: unknown;
      readonly archiveKey?: unknown;
    };

    const key =
      job.kind === "restore" && input.source === "upload" && typeof input.inputKey === "string"
        ? input.inputKey
        : job.kind === "cutover" &&
            input.action === "import" &&
            typeof input.archiveKey === "string"
          ? input.archiveKey
          : undefined;

    if (!key) return;

    const r2 = yield* R2;
    yield* r2.delete(key).pipe(
      Effect.catch((error) =>
        Effect.logWarning("Could not remove a staged tenant job input", { jobId: job.id, error }),
      ),
    );
  });
