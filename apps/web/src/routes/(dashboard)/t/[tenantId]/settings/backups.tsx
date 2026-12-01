import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { queryOptions, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { Option, Schema } from "effect";
import { TENANT_IMPORT_MAX_BYTES, TenantExportEnvelope } from "@mattrax/enterprise-domain/client";
import type {
  BackupUploadRestoreResponse,
  TenantImportRequest,
  TenantJobInfo,
} from "@mattrax/enterprise-domain/client";
import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { ErrorText, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import { Button } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@mattrax/ui";
import { Input } from "@mattrax/ui";
import { useTenantProfileDraft } from "~/components/settings/tenant-profile-draft";
import StatusChip from "~/components/settings/status-chip";
import { enterprise, enterpriseKeys, enterpriseQueries } from "~/lib/enterprise";
import { collectAllPages } from "~/lib/enterprise/complete-list";
import type { BackupRunInfo } from "~/lib/enterprise";
import {
  optimisticallyRemoveCollectionItems,
  optimisticallyUpdateCollection,
} from "~/lib/optimistic";
import { preloadSettingsPage } from "~/components/settings/preload";
import { queryClient } from "~/lib/query-client";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";
import { downloadBlob } from "~/lib/download";
import { describeTenantJob, pollTenantJob } from "~/lib/tenant-job";
import { responseFailure } from "~/components/settings/http-failure";
import { previewTenantRestore } from "~/lib/backup-restore";
import type {
  RestoreCollectionDiff,
  RestoreCollectionKey,
  RestorePreview,
} from "~/lib/backup-restore";

export const route = {
  preload: (args: RoutePreloadFuncArgs) =>
    preloadSettingsPage(args, [
      {
        permission: "backups.read",
        load: async () => {
          await queryClient.ensureQueryData(enterpriseQueries.backups(args.params.tenantId));
        },
      },
    ]),
};

const collectionLabels: Record<RestoreCollectionKey, string> = {
  groups: "Groups",
  policies: "Policies",
  applications: "Applications",
  preRegistrations: "Pre-registrations",
};

const decodeBundle = Schema.decodeUnknownOption(TenantExportEnvelope);

const formatBackupSize = (bytes: number | null | undefined) => {
  if (bytes == null) return "—";

  if (bytes < 1024) return `${bytes} B`;

  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;

  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
};

const names = (entries: ReadonlyArray<string>) => {
  const visible = entries.slice(0, 8);
  const remaining = entries.length - visible.length;

  return (
    <span>
      {visible.join(", ")}
      {remaining > 0 ? ` and ${remaining} more` : ""}
    </span>
  );
};

function DiffSummary(props: {
  diff: RestoreCollectionDiff;
  collection: RestoreCollectionKey;
  pending: boolean;
  incomplete: boolean;
}) {
  const counts = () => !props.pending && props.diff.comparable;
  // Loading and "too large to compare" both have no numbers, but they mean
  // different things to the reader.
  const missing = () => (props.incomplete ? "too large" : "—");

  return (
    <tr>
      <td class="px-3 py-2 text-muted-foreground">{collectionLabels[props.collection]}</td>
      <td class="px-3 py-2 text-muted-foreground">{props.diff.inFile}</td>
      <td class="px-3 py-2 text-success">
        {counts() ? `+${props.diff.added.length}` : missing()}
      </td>
      <td class="px-3 py-2 text-destructive">
        {counts() ? `−${props.diff.removed.length}` : missing()}
      </td>
      <td class="px-3 py-2 text-warning-foreground">
        {counts() ? props.diff.changed.length : missing()}
      </td>
    </tr>
  );
}

function RestoreDiff(props: {
  preview: RestorePreview;
  pending: boolean;
  incomplete: boolean;
  currentSlug?: string;
}) {
  const collectionKeys = Object.keys(collectionLabels) as RestoreCollectionKey[];

  const entries = (kind: "removed" | "changed" | "added") =>
    collectionKeys.flatMap((key) => {
      const diff = props.preview.collections[key];

      // Counts-only or still-loading rows are not a reason to list every file
      // entry as added.
      if (!diff.comparable || props.pending) return [];

      return diff[kind].map((name) => `${collectionLabels[key]}: ${name}`);
    });
  const removed = () => entries("removed");
  const changed = () => entries("changed");
  const added = () => entries("added");
  const comparable = () => collectionKeys.some((key) => props.preview.collections[key].comparable);

  return (
    <div class="grid gap-3">
      <div class="rounded-lg border border-border bg-surface p-3 text-xs">
        <p class="font-medium text-foreground">
          {props.preview.source.name}
          <Show when={props.preview.source.slug}>
            <span class="font-normal text-muted-foreground"> ({props.preview.source.slug})</span>
          </Show>
        </p>
        <p class="mt-0.5 text-muted-foreground">
          Exported{" "}
          <TimeHoverCard
            label="Exported"
            value={props.preview.exportedAt}
            display="local"
            class="inline w-auto"
          />{" "}
          · {props.preview.totals.groups} groups · {props.preview.totals.policies} policies ·{" "}
          {props.preview.totals.applications} applications · {props.preview.totals.preRegistrations}{" "}
          pre-registrations · {props.preview.totals.deviceAssignments} device assignments ·{" "}
          {props.preview.totals.userAssignments} user assignments
        </p>
        <Show
          when={
            props.currentSlug !== undefined &&
            props.preview.source.slug !== null &&
            props.preview.source.slug !== props.currentSlug
          }
        >
          <p class="mt-1 font-medium text-destructive">
            This file is from tenant “{props.preview.source.slug}”, not “{props.currentSlug}”.
          </p>
        </Show>
        <Show when={props.preview.replacesEnrollment}>
          <p class="mt-1 text-muted-foreground">Enrollment settings will be replaced.</p>
        </Show>
        <Show when={props.preview.profile.changes.length > 0}>
          <p class="mt-1.5 text-muted-foreground">
            Profile changes:{" "}
            {props.preview.profile.changes
              .map(
                (change) =>
                  `${change.label} ${change.from || "(empty)"} → ${change.to || "(empty)"}`,
              )
              .join("; ")}
          </p>
        </Show>
      </div>

      <div class="overflow-x-auto rounded-lg border border-border">
        <table class="w-full text-left text-xs">
          <thead class="border-b border-border bg-surface uppercase tracking-widest text-muted-foreground">
            <tr>
              <th class="px-3 py-2 font-medium">Collection</th>
              <th class="px-3 py-2 font-medium">In file</th>
              <th class="px-3 py-2 font-medium">Added</th>
              <th class="px-3 py-2 font-medium">Removed</th>
              <th class="px-3 py-2 font-medium">Changed</th>
            </tr>
          </thead>
          <tbody class="divide-y divide-border">
            <For each={collectionKeys}>
              {(key) => (
                <DiffSummary
                  diff={props.preview.collections[key]}
                  collection={key}
                  pending={props.pending}
                  incomplete={props.incomplete}
                />
              )}
            </For>
          </tbody>
        </table>
      </div>

      <Show when={props.pending}>
        <p class="text-xs text-muted-foreground">Comparing with this tenant…</p>
      </Show>
      <Show when={!props.pending && props.incomplete}>
        <p class="text-xs text-warning-foreground">
          This tenant has more groups, policies or applications than the browser comparison reads
          in one pass (10,000 rows per collection), so this file is too large to compare here. Only
          the counts in the file are shown.
        </p>
      </Show>
      <Show when={!props.pending && !props.incomplete && !comparable()}>
        <p class="text-xs text-muted-foreground">
          Your role cannot read some current groups, policies, applications or pre-registrations, so
          only the counts in the file are shown.
        </p>
      </Show>

      <p class="text-xs text-muted-foreground">
        Every policy configuration, scope, group rule, membership, installer and direct assignment
        is replaced verbatim from the file. The table compares names and summary fields only.
      </p>

      <Show when={removed().length > 0}>
        <div class="rounded-lg border border-destructive/25 bg-destructive/[0.07] p-3 text-xs">
          <p class="font-medium text-destructive">Will be removed</p>
          <p class="mt-1 text-muted-foreground">{names(removed())}</p>
        </div>
      </Show>

      <Show when={changed().length > 0}>
        <div class="rounded-lg border border-warning/25 bg-warning/[0.07] p-3 text-xs">
          <p class="font-medium text-warning-foreground">Will be replaced</p>
          <p class="mt-1 text-muted-foreground">{names(changed())}</p>
        </div>
      </Show>

      <Show when={added().length > 0}>
        <div class="rounded-lg border border-border bg-surface p-3 text-xs">
          <p class="font-medium text-foreground">Will be added</p>
          <p class="mt-1 text-muted-foreground">{names(added())}</p>
        </div>
      </Show>

      <Show when={(props.preview.applicationsWithoutFiles ?? 0) > 0}>
        <div class="rounded-lg border border-warning/25 bg-warning/[0.07] p-3 text-xs">
          <p class="font-medium text-warning-foreground">
            {props.preview.applicationsWithoutFiles} application
            {props.preview.applicationsWithoutFiles === 1 ? "" : "s"}{" "}
            {props.preview.applicationsWithoutFiles === 1 ? "needs" : "need"} their files
            re-uploaded
          </p>
          <p class="mt-1 text-muted-foreground">
            These entries reference uploaded files that are not in this file or belong to another
            tenant. The application entries are restored, but their files must be uploaded again.
          </p>
        </div>
      </Show>
    </div>
  );
}

export default function BackupsSettingsPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const { tenant } = useTenantProfileDraft();
  const canRead = () => can("backups.read");
  const canWrite = () => can("backups.write");

  // Backups are an operational admin surface. Skip the request entirely for
  // roles that cannot read it instead of retrying a 403 on every visit.
  const backups = useQuery(() => ({
    ...enterpriseQueries.backups(params.tenantId),
    enabled: canRead(),
    retry: false,
  }));

  const [backupDownloadError, setBackupDownloadError] = createSignal<unknown>(null);
  const [backupActionError, setBackupActionError] = createSignal<unknown>(null);
  const [backupProgress, setBackupProgress] = createSignal<TenantJobInfo | null>(null);

  let jobAbort: AbortController | undefined;
  const beginJobPoll = () => {
    jobAbort?.abort();
    jobAbort = new AbortController();

    return jobAbort.signal;
  };

  onCleanup(() => jobAbort?.abort());

  const backupNow = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async () => {
      setBackupProgress(null);
      const run = await enterprise.runTenantBackup(params.tenantId);

      if (run.jobId) {
        const job = await pollTenantJob(
          params.tenantId ?? "",
          run.jobId,
          setBackupProgress,
          { signal: beginJobPoll() },
        );

        if (job.status !== "succeeded")
          throw new Error(job.lastError ?? "The backup did not complete.");
      }

      return run;
    },
    onSuccess: async () => {
      setBackupProgress(null);
      await qc.invalidateQueries({ queryKey: enterpriseKeys.backups(params.tenantId) });
    },
    onError: () => setBackupProgress(null),
  }));

  const refetchBackups = () =>
    qc.invalidateQueries({ queryKey: enterpriseKeys.backups(params.tenantId) });

  const [deleteBackupTarget, setDeleteBackupTarget] = createSignal<{
    id: string;
    startedAt: string;
  } | null>(null);

  const [restoreOpen, setRestoreOpen] = createSignal(false);
  const [restoreFileName, setRestoreFileName] = createSignal("");
  const [restoreBundle, setRestoreBundle] = createSignal<TenantExportEnvelope | null>(null);
  const [restoreError, setRestoreError] = createSignal<unknown>(null);
  const [restoreConfirm, setRestoreConfirm] = createSignal("");
  const [restoreResult, setRestoreResult] = createSignal<BackupUploadRestoreResponse | null>(null);
  const [restoreProgress, setRestoreProgress] = createSignal<TenantJobInfo | null>(null);
  const [previewPending, setPreviewPending] = createSignal(false);
  const [changedPolicies, setChangedPolicies] = createSignal<ReadonlyArray<string>>([]);

  let restoreFileInput: HTMLInputElement | undefined;
  /** Ignores a slow file read or preview whose selection has already changed. */
  let restoreGeneration = 0;

  /**
   * Solid Query v6 calls `onMutate` without forwarding its return value to
   * `onError`, so a rollback closure has to live beside the mutation.
   * Keeping the promise preserves the helper's cancel-then-snapshot order.
   */
  let pendingPinRestore: Promise<() => void> | undefined;

  const pinBackup = useMutation(() => ({
    // The failure renders inline beside the table, so the global toast would
    // repeat the same message.
    meta: { inlineError: true },
    mutationFn: (run: { id: string; retention: string }) =>
      run.retention === "pinned"
        ? enterprise.unpinTenantBackup(params.tenantId, run.id)
        : enterprise.pinTenantBackup(params.tenantId, run.id),
    onMutate: (run) => {
      const pinned = run.retention !== "pinned";
      setBackupActionError(null);
      pendingPinRestore = optimisticallyUpdateCollection(
        qc,
        enterpriseKeys.backups(params.tenantId),
        "backups",
        (rows: BackupRunInfo[]) =>
          rows.map((row): BackupRunInfo =>
            row.id === run.id ? { ...row, retention: pinned ? "pinned" : "default" } : row,
          ),
      );
    },
    onSuccess: () => {
      pendingPinRestore = undefined;
      void refetchBackups();
    },
    onError: (error) => {
      const restore = pendingPinRestore;
      pendingPinRestore = undefined;
      void restore?.then((revert) => revert());
      setBackupActionError(error);
    },
  }));

  const removeBackup = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (id: string) => enterprise.deleteTenantBackup(params.tenantId, id),
    onMutate: async (id) => {
      setBackupActionError(null);

      return optimisticallyRemoveCollectionItems(
        qc,
        enterpriseKeys.backups(params.tenantId),
        "backups",
        [id],
      );
    },
    onSuccess: () => {
      setDeleteBackupTarget(null);
      void refetchBackups();
    },
    onError: (error, _variables, restore) => {
      restore?.();
      setBackupActionError(error);
    },
  }));

  const restoreFromUpload = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async (input: { bundle: TenantImportRequest; confirm: string }) => {
      setRestoreProgress(null);
      const started = await enterprise.restoreTenantBackupFromUpload(
        params.tenantId,
        input.bundle,
        input.confirm,
      );
      const job = await pollTenantJob(
        params.tenantId ?? "",
        started.jobId,
        setRestoreProgress,
        { signal: beginJobPoll() },
      );

      if (job.status !== "succeeded")
        throw new Error(job.lastError ?? "The restore did not complete.");

      setRestoreProgress(null);
      return job.result as BackupUploadRestoreResponse;
    },
    onMutate: () => setBackupActionError(null),
    onSuccess: async (result) => {
      setRestoreResult(result);
      const organizationId = tenant.data?.id;

      // A restore replaces groups, policies, applications, assignments and
      // enrollment, so every tenant-scoped cache can now be stale. Invalidate
      // the whole tenant slice instead of enumerating each list and detail key.
      await Promise.all([
        refetchBackups(),
        qc.invalidateQueries({ queryKey: enterpriseKeys.tenants() }),
        organizationId
          ? qc.invalidateQueries({
              predicate: (query) =>
                query.queryKey[0] === "enterprise" && query.queryKey[2] === organizationId,
            })
          : Promise.resolve(),
      ]);
    },
    onError: setBackupActionError,
  }));

  // The diff only needs the current rows once a file has been chosen, and only
  // for collections this role can read. A comparison is only meaningful over
  // the whole collection, so these read every page (bounded) instead of the
  // single capped page the rest of the UI shows.
  const compareGroups = useQuery(() =>
    queryOptions({
      queryKey: [...enterpriseKeys.list(params.tenantId, "group"), "restore-compare"],
      queryFn: () =>
        collectAllPages(async (offset, limit) => {
          const page = await enterprise.list(
            params.tenantId,
            "group",
            undefined,
            {},
            { limit, offset },
          );

          return { items: page.rows, total: page.total };
        }),
      enabled: restoreBundle() !== null && can("groups.read"),
      retry: false,
    }),
  );
  const comparePolicies = useQuery(() =>
    queryOptions({
      queryKey: [...enterpriseKeys.list(params.tenantId, "policy"), "restore-compare"],
      queryFn: () =>
        collectAllPages(async (offset, limit) => {
          const page = await enterprise.list(
            params.tenantId,
            "policy",
            undefined,
            {},
            { limit, offset },
          );

          return { items: page.rows, total: page.total };
        }),
      enabled: restoreBundle() !== null && can("policies.read"),
      retry: false,
    }),
  );
  const compareApplications = useQuery(() =>
    queryOptions({
      queryKey: [...enterpriseKeys.applications(params.tenantId), "restore-compare"],
      queryFn: () =>
        collectAllPages(async (offset, limit) => {
          const page = await enterprise.listApplications(params.tenantId, { limit, offset });

          return { items: page.applications, total: page.total };
        }),
      enabled: restoreBundle() !== null && can("applications.read"),
      retry: false,
    }),
  );
  const comparePreRegistrations = useQuery(() => ({
    ...enterpriseQueries.devicePreRegistrations(params.tenantId),
    enabled: restoreBundle() !== null && can("devices.read"),
    retry: false,
  }));

  /**
   * A collection past the comparison ceiling is not comparable; it must read
   * differently from a still-loading collection.
   */
  const comparisonIncomplete = () =>
    (compareGroups.data !== undefined && !compareGroups.data.complete) ||
    (comparePolicies.data !== undefined && !comparePolicies.data.complete) ||
    (compareApplications.data !== undefined && !compareApplications.data.complete);

  const comparisonPending = () =>
    (can("groups.read") && compareGroups.isPending) ||
    (can("policies.read") && comparePolicies.isPending) ||
    (can("applications.read") && compareApplications.isPending) ||
    (can("devices.read") && comparePreRegistrations.isPending);

  const restorePreview = createMemo(() => {
    const bundle = restoreBundle();

    if (!bundle) return undefined;

    // Only a complete read can be diffed. An incomplete one is handed over as
    // missing so the preview reports "cannot compare" instead of mislabelling
    // every row past the page as added.
    return previewTenantRestore(bundle, {
      organizationId: tenant.data?.id,
      profile: tenant.data ?? null,
      groups: compareGroups.data?.complete ? compareGroups.data.rows : undefined,
      policies: comparePolicies.data?.complete ? comparePolicies.data.rows : undefined,
      applications: compareApplications.data?.complete ? compareApplications.data.rows : undefined,
      preRegistrations: comparePreRegistrations.data?.rows,
      policyConfigurationChanges: changedPolicies(),
    });
  });

  const latestBackup = () => backups.data?.backups?.[0];

  const backupWarning = () => {
    const latest = latestBackup();

    if (!latest) return "No backup has run yet.";

    if (latest.status === "failed") return "The most recent backup failed.";
    if (latest.status === "running") return "A backup is running.";

    const age = Date.now() - new Date(latest.startedAt).getTime();

    if (Number.isFinite(age) && age > 48 * 60 * 60 * 1000)
      return "The latest backup is over two days old.";

    return null;
  };

  const downloadBackup = async (id: string) => {
    setBackupDownloadError(null);

    try {
      const response = await enterprise.downloadTenantBackup(params.tenantId, id);

      if (!response.ok)
        throw await responseFailure(response, "Download failed (" + response.status + ")");
      const disposition = response.headers.get("Content-Disposition") ?? "";
      const filename =
        /filename="([^"]+)"/.exec(disposition)?.[1] ??
        "tenant-" + (tenant.data?.slug ?? params.tenantId ?? "backup") + "-backup.json";

      const body = await response.text();
      Schema.decodeUnknownSync(TenantExportEnvelope)(JSON.parse(body));
      downloadBlob(new Blob([body], { type: "application/json" }), filename);
    } catch (error) {
      setBackupDownloadError(error);
    }
  };

  /** Allow choosing the same path again after a failed decode or preview. */
  const clearRestoreFileSelection = () => {
    if (restoreFileInput) restoreFileInput.value = "";
  };

  const resetRestore = () => {
    restoreGeneration += 1;
    setRestoreFileName("");
    setRestoreBundle(null);
    setRestoreError(null);
    setRestoreConfirm("");
    setRestoreResult(null);
    setRestoreProgress(null);
    setPreviewPending(false);
    setChangedPolicies([]);
    setBackupActionError(null);
    clearRestoreFileSelection();
  };

  const openRestore = () => {
    resetRestore();
    setRestoreOpen(true);
  };

  const chooseRestoreFile = () => restoreFileInput?.click();

  /**
   * The server validates the same bundle the restore endpoint will receive
   * before approval, and returns which policy payloads actually change. The
   * generation token keeps a slow response for file A from overwriting file B.
   */
  const loadServerPreview = async (bundle: TenantImportRequest, generation: number) => {
    setPreviewPending(true);
    setChangedPolicies([]);

    try {
      const result = await enterprise.previewTenantBackupRestore(params.tenantId, bundle);

      if (generation !== restoreGeneration) return;

      setChangedPolicies(result.changedPolicies);
    } catch (error) {
      if (generation !== restoreGeneration) return;

      setRestoreError(error);
      setRestoreBundle(null);
      clearRestoreFileSelection();
    } finally {
      if (generation === restoreGeneration) setPreviewPending(false);
    }
  };

  const readRestoreFile = async (file: File | undefined) => {
    const generation = ++restoreGeneration;

    setRestoreFileName(file?.name ?? "");
    setRestoreBundle(null);
    setRestoreResult(null);
    setRestoreError(null);
    setRestoreConfirm("");
    setPreviewPending(false);
    setChangedPolicies([]);
    setBackupActionError(null);

    if (!file) return;

    try {
      if (file.size > TENANT_IMPORT_MAX_BYTES)
        throw new Error(
          `The file is too large. The limit is ${TENANT_IMPORT_MAX_BYTES / 1024} KB.`,
        );
      const text = await file.text();

      if (generation !== restoreGeneration) return;
      let raw: unknown;

      try {
        raw = JSON.parse(text);
      } catch {
        throw new Error("This file is not valid JSON.");
      }

      if (typeof raw === "object" && raw !== null && "version" in raw && raw.version !== 1)
        throw new Error(
          `Unsupported backup version ${String((raw as { version: unknown }).version)}. This server restores version 1.`,
        );

      const bundle = Option.getOrUndefined(decodeBundle(raw));

      if (!bundle)
        throw new Error(
          "This file is not a compatible Mattrax backup or tenant export. It may come from an incompatible version.",
        );

      if (generation !== restoreGeneration) return;

      setRestoreBundle(bundle);
      void loadServerPreview(bundle, generation);
    } catch (error) {
      if (generation !== restoreGeneration) return;

      setRestoreError(error);
      clearRestoreFileSelection();
    }
  };

  const runRestore = () => {
    const bundle = restoreBundle();

    if (!bundle) return;

    restoreFromUpload.mutate({ bundle, confirm: restoreConfirm() });
  };

  return (
    <div class="grid gap-5">
      <Show
        when={canRead()}
        fallback={<ReadOnlyNotice>Your role cannot view tenant backups.</ReadOnlyNotice>}
      >
        <QueryError error={backups.error} onRetry={() => void backups.refetch()} />

        <Panel
          title="Tenant backups"
          description="Daily JSON backups. Restoring replaces this tenant's configuration from a downloaded file."
        >
          <div class="flex flex-wrap items-center justify-between gap-3">
            <p class="text-xs text-muted-foreground">
              <Show
                when={latestBackup()}
                fallback={<>No backup has run yet.</>}
              >
                {(latest) => (
                  <>
                    Last backup:{" "}
                    <TimeHoverCard
                      label="Last backup"
                      value={latest().startedAt}
                      display="local"
                      class="inline w-auto"
                    />
                  </>
                )}
              </Show>
            </p>
            <div class="flex flex-wrap gap-2">
              <Button
                variant="outline"
                onClick={() => backupNow.mutate()}
                disabled={!canWrite() || backupNow.isPending}
              >
                {backupNow.isPending ? "Backing up…" : "Back up now"}
              </Button>
              <Button variant="outline" onClick={openRestore} disabled={!canWrite()}>
                Restore from file
              </Button>
            </div>
          </div>

          <Show when={!canWrite()}>
            <ReadOnlyNotice class="mt-3">
              Your role can view and download backups but cannot restore them.
            </ReadOnlyNotice>
          </Show>

          <Show when={backups.isError || backupNow.isError}>
            <ErrorText error={backups.error ?? backupNow.error} />
          </Show>
          <Show when={backupNow.isPending && backupProgress()}>
            {(job) => (
              <p role="status" class="mt-2 text-xs text-muted-foreground">
                {describeTenantJob(job())}
              </p>
            )}
          </Show>
          <Show when={backupDownloadError()}>{(error) => <ErrorText error={error()} />}</Show>

          <Show when={backupWarning()}>
            {(warning) => (
              <p
                role="status"
                class={
                  latestBackup()?.status === "failed"
                    ? "mt-3 rounded-lg border border-destructive/25 bg-destructive/[0.07] px-3 py-2 text-xs text-destructive"
                    : "mt-3 rounded-lg border border-warning/25 bg-warning/[0.07] px-3 py-2 text-xs text-warning-foreground"
                }
              >
                {warning()}
              </p>
            )}
          </Show>

          <Show when={(backups.data?.backups ?? []).length > 0}>
            <div class="mt-4 overflow-x-auto rounded-lg border border-border">
              <table class="w-full min-w-136 text-left text-xs">
                <thead class="border-b border-border bg-surface text-xs uppercase tracking-widest text-muted-foreground">
                  <tr>
                    <th class="px-3 py-2 font-medium">Started</th>
                    <th class="px-3 py-2 font-medium">Trigger</th>
                    <th class="px-3 py-2 font-medium">Status</th>
                    <th class="px-3 py-2 font-medium">Size</th>
                    <th class="px-3 py-2 font-medium" />
                  </tr>
                </thead>
                <tbody class="divide-y divide-border">
                  {(backups.data?.backups ?? []).slice(0, 8).map((run) => (
                    <tr class="transition-colors duration-150 ease-swift hover:bg-surface">
                      <td class="whitespace-nowrap px-3 py-2 text-muted-foreground">
                        <TimeHoverCard
                          label="Backup started"
                          value={run.startedAt}
                          display="local"
                          focusable={false}
                          class="w-auto whitespace-nowrap"
                        />
                      </td>
                      <td class="px-3 py-2 capitalize text-muted-foreground">{run.trigger}</td>
                      <td class="px-3 py-2">
                        <StatusChip
                          tone={
                            run.status === "succeeded"
                              ? "success"
                              : run.status === "failed"
                                ? "danger"
                                : "warning"
                          }
                          capitalize
                        >
                          {run.status}
                        </StatusChip>
                        <Show when={run.retention === "pinned"}>
                          <span class="ml-1 text-xs font-medium text-warning-foreground">
                            pinned
                          </span>
                        </Show>
                        <Show when={run.error}>
                          <span class="ml-1 text-xs text-destructive" title={run.error ?? ""}>
                            ({run.error?.slice(0, 60)})
                          </span>
                        </Show>
                      </td>
                      <td class="px-3 py-2 text-muted-foreground">
                        {formatBackupSize(run.sizeBytes)}
                      </td>
                      <td class="px-3 py-2 text-right">
                        <div class="flex flex-wrap items-center justify-end gap-x-3 gap-y-1">
                          <Show when={run.status === "succeeded"}>
                            <Button
                              type="button"
                              variant="link"
                              size="xs"
                              onClick={() => void downloadBackup(run.id)}
                            >
                              Download
                            </Button>
                          </Show>
                          <Show when={run.status !== "running"}>
                            <Button
                              type="button"
                              variant="link"
                              size="xs"
                              disabled={!canWrite()}
                              onClick={() => pinBackup.mutate(run)}
                            >
                              {run.retention === "pinned" ? "Unpin" : "Pin"}
                            </Button>
                            <Button
                              type="button"
                              variant="link"
                              size="xs"
                              disabled={!canWrite()}
                              onClick={() =>
                                setDeleteBackupTarget({ id: run.id, startedAt: run.startedAt })
                              }
                            >
                              <span class="text-destructive">Delete</span>
                            </Button>
                          </Show>
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </Show>

          <ErrorText error={backupActionError()} />
        </Panel>

        <input
          ref={(element) => {
            restoreFileInput = element;
          }}
          type="file"
          accept="application/json,.json"
          class="hidden"
          aria-label="Backup file"
          onChange={(event) => void readRestoreFile(event.currentTarget.files?.[0])}
        />

        <Dialog
          open={restoreOpen()}
          onOpenChange={(open) => {
            setRestoreOpen(open);

            if (!open) resetRestore();
          }}
        >
          <DialogContent>
            <DialogHeader>
              <DialogTitle>Restore from a file</DialogTitle>
              <DialogDescription>
                Replaces this tenant's groups, policies, applications and pre-registrations.
                Members, devices and certificates are kept.
              </DialogDescription>
            </DialogHeader>

            <Show
              when={restoreResult()}
              fallback={
                <>
                  <div class="flex flex-wrap items-center gap-2">
                    <Button variant="outline" onClick={chooseRestoreFile}>
                      {restoreFileName() ? "Choose another file" : "Choose backup file"}
                    </Button>
                    <Show when={restoreFileName()}>
                      <span class="min-w-0 break-all text-xs text-muted-foreground">
                        {restoreFileName()}
                      </span>
                    </Show>
                  </div>

                  <ErrorText error={restoreError()} />

                  <Show when={restorePreview()}>
                    {(preview) => (
                      <RestoreDiff
                        preview={preview()}
                        pending={comparisonPending() || previewPending()}
                        incomplete={comparisonIncomplete()}
                        currentSlug={tenant.data?.slug}
                      />
                    )}
                  </Show>

                  <Show when={restoreBundle()}>
                    <Show
                      when={tenant.data?.slug}
                      fallback={
                        <p class="text-xs text-muted-foreground">Loading tenant details…</p>
                      }
                    >
                      {(slug) => (
                        <div class="grid gap-2">
                          <p class="text-xs text-muted-foreground">
                            Type the tenant slug <span class="font-mono font-medium">{slug()}</span>{" "}
                            to confirm.
                          </p>
                          <Input
                            value={restoreConfirm()}
                            onInput={(event) => setRestoreConfirm(event.currentTarget.value)}
                            placeholder={slug()}
                          />
                        </div>
                      )}
                    </Show>
                  </Show>

                  <ErrorText error={backupActionError()} />

                  <Show when={restoreBundle()}>
                    <p class="text-xs text-muted-foreground">
                      A pinned snapshot is taken before anything changes, so the previous state can
                      be restored.
                    </p>
                  </Show>
                  <Show when={restoreFromUpload.isPending && restoreProgress()}>
                    {(job) => (
                      <p role="status" class="text-xs text-muted-foreground">
                        {describeTenantJob(job())}
                      </p>
                    )}
                  </Show>
                </>
              }
            >
              {(result) => (
                <div class="space-y-2 rounded-lg border border-success/25 bg-success/[0.07] p-3 text-sm">
                  <p class="font-medium text-success">Tenant restored</p>
                  <p class="text-muted-foreground">
                    {result().counts.groups} groups, {result().counts.policies} policies,{" "}
                    {result().counts.applications} applications and{" "}
                    {result().counts.preRegistrations} pre-registrations.
                  </p>
                  <Show when={result().skipped.deviceAssignments > 0}>
                    <p class="text-xs text-muted-foreground">
                      {result().skipped.deviceAssignments} direct device assignment
                      {result().skipped.deviceAssignments === 1 ? "" : "s"} referenced a device that
                      no longer exists and{" "}
                      {result().skipped.deviceAssignments === 1 ? "was" : "were"} skipped.
                    </p>
                  </Show>
                  <Show when={result().skipped.devices > 0}>
                    <p class="text-xs text-muted-foreground">
                      {result().skipped.devices} group device membership
                      {result().skipped.devices === 1 ? "" : "s"} referenced a device that no longer
                      exists and {result().skipped.devices === 1 ? "was" : "were"} skipped.
                    </p>
                  </Show>
                  <Show when={(result().skipped.directoryLinks ?? 0) > 0}>
                    <p class="text-xs text-muted-foreground">
                      {result().skipped.directoryLinks} directory group link
                      {result().skipped.directoryLinks === 1 ? "" : "s"}{" "}
                      {result().skipped.directoryLinks === 1 ? "was" : "were"} dropped because the
                      directory group is gone or the group is dynamic.
                    </p>
                  </Show>
                  <Show when={result().applicationsWithoutFiles > 0}>
                    <p class="text-xs text-muted-foreground">
                      {result().applicationsWithoutFiles} uploaded application
                      {result().applicationsWithoutFiles === 1 ? "" : "s"} still{" "}
                      {result().applicationsWithoutFiles === 1 ? "needs" : "need"} their files
                      re-uploaded.
                    </p>
                  </Show>
                  <p class="text-xs text-muted-foreground">
                    The pre-restore snapshot is <code>{result().preRestoreBackupId}</code>.
                  </p>
                </div>
              )}
            </Show>

            <DialogFooter>
              <Show
                when={restoreResult()}
                fallback={
                  <>
                    <Button variant="outline" onClick={() => setRestoreOpen(false)}>
                      Cancel
                    </Button>
                    <Button
                      disabled={
                        !restoreBundle() ||
                        !restorePreview() ||
                        !tenant.data?.slug ||
                        comparisonPending() ||
                        previewPending() ||
                        restoreConfirm() !== tenant.data?.slug ||
                        restoreFromUpload.isPending ||
                        !canWrite()
                      }
                      onClick={runRestore}
                    >
                      {restoreFromUpload.isPending ? "Restoring…" : "Restore tenant"}
                    </Button>
                  </>
                }
              >
                <Button onClick={() => setRestoreOpen(false)}>Close</Button>
              </Show>
            </DialogFooter>
          </DialogContent>
        </Dialog>

        <ConfirmDialog
          open={deleteBackupTarget() !== null}
          onOpenChange={(open) => {
            if (!open) setDeleteBackupTarget(null);
          }}
          title="Delete this backup?"
          description={
            deleteBackupTarget() ? (
              <>
                The backup from{" "}
                <TimeHoverCard
                  label="Backup"
                  value={deleteBackupTarget()!.startedAt}
                  display="local"
                  class="inline w-auto"
                />{" "}
                and its stored object are removed permanently.
              </>
            ) : (
              ""
            )
          }
          confirmLabel="Delete backup"
          destructive
          pending={removeBackup.isPending}
          onConfirm={() => {
            const target = deleteBackupTarget();

            if (target) removeBackup.mutate(target.id);
          }}
        />
      </Show>
    </div>
  );
}
