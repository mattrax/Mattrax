import type { TenantJobInfo } from "@mattrax/enterprise-domain/client";
import { enterprise } from "~/lib/enterprise";
import { downloadBlob } from "~/lib/download";
import { responseFailure } from "~/components/settings/http-failure";

const POLL_INTERVAL_MS = 1_200;

export const tenantJobTerminal = (job: TenantJobInfo) =>
  job.status === "succeeded" || job.status === "failed" || job.status === "cancelled";

/**
 * Poll a durable job until it reaches a terminal state. Progress is pushed to
 * the caller after every poll so a multi-minute export shows real movement.
 */
export const pollTenantJob = async (
  tenantId: string,
  jobId: string,
  onProgress?: (job: TenantJobInfo) => void,
): Promise<TenantJobInfo> => {
  for (;;) {
    const job = await enterprise.getTenantJob(tenantId, jobId);
    onProgress?.(job);

    if (tenantJobTerminal(job)) return job;

    await new Promise<void>((resolve) => {
      setTimeout(resolve, POLL_INTERVAL_MS);
    });
  }
};

export const describeTenantJob = (job: TenantJobInfo): string => {
  const progress = job.progress;

  if (!progress) return job.status;

  const phase = progress.phase ? progress.phase.replaceAll(/[-_]/g, " ") : job.status;
  const total = progress.total;

  return total == null
    ? `${phase} · ${progress.processed} processed`
    : `${phase} · ${progress.processed}/${total}`;
};

/** Download a finished job's artifact, preserving the server's filename. */
export const saveTenantJobArtifact = async (
  tenantId: string,
  jobId: string,
  fallbackFilename: string,
  options: { readonly stepUp?: false | "cutover-export" } = {},
): Promise<void> => {
  const response = await enterprise.downloadTenantJobArtifact(tenantId, jobId, options);

  if (!response.ok)
    throw await responseFailure(response, "Download failed (" + response.status + ")");

  const disposition = response.headers.get("Content-Disposition") ?? "";
  const filename = /filename="([^"]+)"/.exec(disposition)?.[1] ?? fallbackFilename;
  const body = await response.text();

  downloadBlob(new Blob([body], { type: "application/json" }), filename);
};
