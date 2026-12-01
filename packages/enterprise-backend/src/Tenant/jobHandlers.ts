import type { TenantJobHandlers } from "./jobs.ts";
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
