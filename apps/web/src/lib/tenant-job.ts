import type { TenantJobInfo } from "@mattrax/enterprise-domain/client";
import { enterprise } from "~/lib/enterprise/clients";
import { downloadBlob } from "~/lib/download";
import { responseFailure } from "~/components/settings/http-failure";

const POLL_INTERVAL_MS = 1_200;
const DEFAULT_POLL_TIMEOUT_MS = 30 * 60 * 1000;

export const tenantJobTerminal = (job: TenantJobInfo) =>
  job.status === "succeeded" || job.status === "failed" || job.status === "cancelled";

const abortError = () => {
  const error = new Error("The job poll was cancelled.");
  error.name = "AbortError";

  return error;
};

const delay = (ms: number, signal?: AbortSignal): Promise<void> =>
  new Promise<void>((resolve, reject) => {
    if (signal?.aborted) {
      reject(abortError());
      return;
    }

    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);

    const onAbort = () => {
      clearTimeout(timer);
      reject(abortError());
    };

    signal?.addEventListener("abort", onAbort, { once: true });
  });

export type TenantJobPollOptions = {
  /** Cancelled on component cleanup so a queued job cannot poll forever. */
  readonly signal?: AbortSignal;
  readonly intervalMs?: number;
  /** Fail a poll that never reaches a terminal state. Defaults to 30 minutes. */
  readonly timeoutMs?: number;
};

/**
 * Poll a durable job until it reaches a terminal state. Progress is pushed to
 * the caller after every poll so a multi-minute export shows real movement.
 * The loop is bounded and cancellable: a stuck/queued job reports a timeout
 * instead of spinning indefinitely.
 */
export const pollTenantJob = async (
  tenantId: string,
  jobId: string,
  onProgress?: (job: TenantJobInfo) => void,
  options: TenantJobPollOptions = {},
): Promise<TenantJobInfo> => {
  const interval = options.intervalMs ?? POLL_INTERVAL_MS;
  const deadline = Date.now() + (options.timeoutMs ?? DEFAULT_POLL_TIMEOUT_MS);

  for (;;) {
    if (options.signal?.aborted) throw abortError();

    const job = await enterprise.getTenantJob(tenantId, jobId);
    onProgress?.(job);

    if (tenantJobTerminal(job)) return job;

    if (Date.now() >= deadline)
      throw new Error(
        "The job is still running and will continue in the background. Check its status again from this page later.",
      );

    await delay(interval, options.signal);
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
