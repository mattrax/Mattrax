import { BackupId, EnrollmentId, JobId } from "@mattrax/crypto";
import type { RouteParam, EnterpriseRequestContext } from "./transport";
import { required, endpoint, cutoverEndpoint, download } from "./transport";
import { Schema } from "effect";
import type {
  CutoverExportRequest,
  CutoverImportRequest,
  CutoverPreviewRequest,
  CutoverPreflightQuery,
  TenantImportRequest,
  BackupUploadRestorePreviewResponse,
  TenantJobInfo,
  TenantJobListQuery,
  TenantJobStarted,
} from "@mattrax/enterprise-domain/client";

/** Tenants, backups, import/export, cutover and onboarding. */
export const createTenantsClient = () => ({
  getEnrollment: (id: RouteParam, code?: string) =>
    endpoint((api) =>
      api.getEnrollment({
        params: { id: EnrollmentId.fromParam(required(id, "id")) },
        query: { code },
      }),
    ),
  listTenants: (context: EnterpriseRequestContext = {}) =>
    endpoint((api) => api.listTenants({}), { ...context }),
  createTenant: (payload: {
    name: string;
    slug: string;
    logo?: string | null;
    displayName?: string | null;
    supportEmail?: string | null;
    brandColor?: string | null;
    metadata?: Record<string, Schema.Json>;
  }) => endpoint((api) => api.createTenant({ payload })),
  /** Queues a versioned JSON export job; poll it, then download the artifact. */
  exportTenant: (tenantId: RouteParam, query: { includeAudit?: boolean } = {}) =>
    endpoint((api) =>
      api.exportTenant({
        params: { tenantId: required(tenantId, "tenantId") },
        query: query.includeAudit ? { includeAudit: "true" } : {},
      }),
    ),
  /** One durable job, including progress and the terminal error. */
  getTenantJob: (tenantId: RouteParam, jobId: RouteParam): Promise<TenantJobInfo> =>
    endpoint((api) =>
      api.getTenantJob({
        params: {
          tenantId: required(tenantId, "tenantId"),
          jobId: JobId.fromParam(required(jobId, "jobId")),
        },
      }),
    ),
  listTenantJobs: (tenantId: RouteParam, query: TenantJobListQuery = {}) =>
    endpoint((api) =>
      api.listTenantJobs({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  /** Header-preserving artifact download once the job has succeeded. */
  downloadTenantJobArtifact: (
    tenantId: RouteParam,
    jobId: RouteParam,
    options: { readonly stepUp?: false | "cutover-export" } = {},
  ) =>
    download(
      () =>
        `/api/v1/tenants/${encodeURIComponent(required(tenantId, "tenantId"))}/jobs/${encodeURIComponent(required(jobId, "jobId"))}/download`,
      { stepUp: options.stepUp ?? false, approvalAction: "tenant.export" },
    ),
  /** Creates a new tenant owned by the caller from an exported bundle. */
  importTenant: (payload: TenantImportRequest) => endpoint((api) => api.importTenant({ payload })),
  /**
   * Encrypted archive with device identities, the SCEP CA and escrowed secrets.
   * Requires `cutover-export` step-up in addition to tenant.export.
   */
  exportTenantCutover: (tenantId: RouteParam, payload: CutoverExportRequest) =>
    cutoverEndpoint(
      (api) =>
        api.exportTenantCutover({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "cutover-export" },
    ),
  /** Verify an archive and list conflicts without writing anything. */
  previewTenantCutover: (payload: CutoverPreviewRequest) =>
    cutoverEndpoint((api) => api.previewTenantCutover({ payload })),
  /** Apply an archive. Requires `cutover-import` step-up. */
  importTenantCutover: (payload: CutoverImportRequest) =>
    cutoverEndpoint((api) => api.importTenantCutover({ payload }), { stepUp: "cutover-import" }),
  /** What a change of ORIGIN breaks, counted for this tenant. */
  getTenantCutoverPreflight: (tenantId: RouteParam, query: CutoverPreflightQuery = {}) =>
    cutoverEndpoint((api) =>
      api.getTenantCutoverPreflight({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  /** Runs a manual backup now and records the attempt. */
  runTenantBackup: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.runTenantBackup({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  /** Recent scheduled/manual backup runs, newest first. */
  listTenantBackups: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listTenantBackups({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  /** Header-preserving backup download with shared step-up/approval retries. */
  downloadTenantBackup: (tenantId: RouteParam, id: RouteParam) =>
    download(
      () =>
        `/api/v1/tenants/${encodeURIComponent(required(tenantId, "tenantId"))}/backups/${encodeURIComponent(required(id, "id"))}/download`,
      { stepUp: "backup-download", approvalAction: "backup.download" },
    ),
  /** Exempt a run from age-based pruning. Requires step-up. */
  pinTenantBackup: (tenantId: RouteParam, id: RouteParam) =>
    endpoint(
      (api) =>
        api.pinTenantBackup({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: BackupId.fromParam(required(id, "id")),
          },
        }),
      { stepUp: "backup-pin" },
    ),
  /** Return a pinned run to the normal retention window. Requires step-up. */
  unpinTenantBackup: (tenantId: RouteParam, id: RouteParam) =>
    endpoint(
      (api) =>
        api.unpinTenantBackup({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: BackupId.fromParam(required(id, "id")),
          },
        }),
      { stepUp: "backup-pin" },
    ),
  /** Delete one run and its stored object. Requires step-up. */
  deleteTenantBackup: (tenantId: RouteParam, id: RouteParam) =>
    endpoint(
      (api) =>
        api.deleteTenantBackup({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: BackupId.fromParam(required(id, "id")),
          },
        }),
      { stepUp: "backup-delete" },
    ),
  /** Compare an uploaded bundle with this tenant before requesting approval. */
  previewTenantBackupRestore: (
    tenantId: RouteParam,
    bundle: TenantImportRequest,
  ): Promise<BackupUploadRestorePreviewResponse> =>
    endpoint((api) =>
      api.previewTenantBackupRestore({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { bundle },
      }),
    ),
  /**
   * Restore an uploaded backup or tenant export in place, after retyping the
   * tenant slug. Requires step-up and the same approval as a stored restore.
   */
  restoreTenantBackupFromUpload: (
    tenantId: RouteParam,
    bundle: TenantImportRequest,
    confirm: string,
  ): Promise<TenantJobStarted> =>
    endpoint(
      (api) =>
        api.restoreTenantBackupFromUpload({
          params: { tenantId: required(tenantId, "tenantId") },
          payload: { confirm, bundle },
        }),
      { stepUp: "backup-restore" },
    ),
  getTenant: (tenantId: RouteParam) =>
    endpoint((api) => api.getTenant({ params: { tenantId: required(tenantId, "tenantId") } })),
  getTenantOnboarding: (tenantId: RouteParam, context: EnterpriseRequestContext = {}) =>
    endpoint(
      (api) => api.getTenantOnboarding({ params: { tenantId: required(tenantId, "tenantId") } }),
      { ...context },
    ),
  patchTenantOnboarding: (
    tenantId: RouteParam,
    dismissed: boolean,
    context: EnterpriseRequestContext = {},
  ) =>
    endpoint(
      (api) =>
        api.patchTenantOnboarding({
          params: { tenantId: required(tenantId, "tenantId") },
          payload: { dismissed },
        }),
      { ...context },
    ),
  patchTenant: (
    tenantId: RouteParam,
    payload: Partial<{
      name: string;
      slug: string;
      logo: string | null;
      displayName: string | null;
      supportEmail: string | null;
      brandColor: string | null;
      metadata: Record<string, Schema.Json> | null;
      appStoreRegion: string | null;
      autoUnlinkUnavailableApplications: boolean;
      applicationUsageEnabled: boolean;
      applicationUsageRetentionDays: number;
      appleWatchEnrollmentEnabled: boolean;
    }>,
  ) =>
    endpoint((api) =>
      api.patchTenant({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  deleteTenant: (tenantId: RouteParam) =>
    endpoint((api) => api.deleteTenant({ params: { tenantId: required(tenantId, "tenantId") } }), {
      stepUp: "tenant-delete",
    }),
});
