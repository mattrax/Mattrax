import { DeviceId, GroupId } from "@mattrax/crypto";
import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { scriptTriggerLabel } from "@mattrax/enterprise-domain/client";
import { DataTable, ErrorText, Page, PageHeader, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import { ScriptEditor } from "~/components/mdm/script-editor";
import PagedPicker, {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import type { ScriptDraftValues } from "~/components/mdm/script-editor";
import StaleWriteBanner from "~/components/stale-write-banner";
import { copyToClipboard, toast, toastFailure } from "~/components/toast";
import { Checkbox } from "@mattrax/ui";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { ChevronDown } from "~/components/ui/app-icons";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type {
  ScriptAssignmentsResponse,
  ScriptDetail,
  ScriptExecutionInfo,
  ScriptInfo,
} from "@mattrax/enterprise-domain/client";
import {
  combineRestores,
  optimisticallyRemoveCollectionItems,
  optimisticallyUpdateCollection,
  optimisticUpdate,
} from "~/lib/optimistic";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { ReadOnlyNotice, AccessDenied, useCan } from "~/lib/permissions";
import { createStaleWriteGuard } from "~/lib/stale-write";
import { handleStaleWriteWithToast } from "~/lib/stale-write-toast";
import { queryClient } from "~/lib/query-client";
import { downloadBlob } from "~/lib/download";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, scriptId } = args.params;

    if (!tenantId || !scriptId) return;

    return preloadPageWithPermissions(args, [
      {
        permission: "scripts.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.script(tenantId, scriptId)),
      },
      {
        permission: "scripts.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.scriptAssignments(tenantId, scriptId)),
      },
      {
        permission: "scripts.read",
        load: () =>
          queryClient.ensureQueryData(
            enterpriseQueries.scriptExecutions(tenantId, scriptId, undefined),
          ),
      },
    ]);
  },
};

/**
 * Re-seed on a script change even with unsaved edits; a background refetch of
 * the same script must not discard them.
 */
export const shouldSeedScriptAssignments = (
  seededScriptId: string | undefined,
  scriptId: string | undefined,
  dirty: boolean,
) => seededScriptId !== scriptId || !dirty;

export type ScriptAssignmentSeed = {
  readonly seededScriptId: string | undefined;
  readonly dirty: boolean;
  readonly groupIds: ReadonlySet<string>;
  readonly deviceIds: ReadonlySet<string>;
};

/**
 * The effect seam for assignment seeding: return the next state, or the same
 * object when a refetch must keep unsaved edits.
 */
export const seedScriptAssignments = (
  state: ScriptAssignmentSeed,
  scriptId: string | undefined,
  data: ScriptAssignmentsResponse | undefined,
): ScriptAssignmentSeed => {
  if (!data || !shouldSeedScriptAssignments(state.seededScriptId, scriptId, state.dirty))
    return state;

  return {
    seededScriptId: scriptId,
    dirty: false,
    groupIds: new Set(data.groups.map((group) => group.id)),
    deviceIds: new Set(data.devices.map((device) => device.id)),
  };
};

const statusVariant = (status: string) => {
  switch (status) {
    case "succeeded":
      return "success";
    case "failed":
      return "destructive";
    case "expired":
      return "warning";
    default:
      return "outline";
  }
};

const outputFor = (run: ScriptExecutionInfo) =>
  [
    `# ${run.scriptName} on ${run.deviceName}`,
    `# status: ${run.status}  exit: ${run.exitCode ?? "—"}  duration: ${run.durationMs ?? "—"}ms`,
    `# ${run.createdAt}`,
    "",
    "## stdout",
    run.stdout || "(empty)",
    "",
    "## stderr",
    run.stderr || "(empty)",
    run.detail ? `\n## detail\n${run.detail}` : "",
  ].join("\n");

const downloadText = (filename: string, text: string) =>
  downloadBlob(new Blob([text], { type: "text/plain;charset=utf-8" }), filename);

export default function ScriptDetailPage() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("scripts.write");

  const script = useQuery(() => enterpriseQueries.script(params.tenantId, params.scriptId));
  const guard = createStaleWriteGuard(() => script.data?.script.updatedAt);
  /** Bumped by "Reload latest" to remount the editor from the saved script. */
  const [seedEpoch, setSeedEpoch] = createSignal(0);

  const assignments = useQuery(() =>
    enterpriseQueries.scriptAssignments(params.tenantId, params.scriptId),
  );

  const [deviceFilter, setDeviceFilter] = createSignal("");

  const executions = useQuery(() =>
    enterpriseQueries.scriptExecutions(
      params.tenantId,
      params.scriptId,
      deviceFilter() || undefined,
    ),
  );

  // Assignment pickers load one bounded, searchable page when opened; the
  // script and its saved assignments are the only reads on mount.
  const [groupPickerOpen, setGroupPickerOpen] = createSignal(false);
  const [devicePickerOpen, setDevicePickerOpen] = createSignal(false);
  const [groupSearch, setGroupSearch] = createSignal("");
  const [deviceSearch, setDeviceSearch] = createSignal("");
  const groupTerm = createDebouncedSignal(groupSearch);
  const deviceTerm = createDebouncedSignal(deviceSearch);

  const groups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, { q: groupTerm(), limit: 50 }),
    enabled: writable() && groupPickerOpen(),
  }));

  const devices = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDevices(params.tenantId, {
      q: deviceTerm(),
      view: "options",
      limit: 50,
    }),
    enabled: writable() && devicePickerOpen(),
  }));

  const [groupIds, setGroupIds] = createSignal<Set<string>>(new Set());
  const [selectedDeviceIds, setSelectedDeviceIds] = createSignal<Set<string>>(new Set());
  const [assignmentsDirty, setAssignmentsDirty] = createSignal(false);

  const groupOptions = createMemo(() =>
    (groups.isSuccess ? groups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({ id: group.id, name: group.name, badge: group.kind })),
    ),
  );
  const deviceOptions = createMemo(() =>
    (devices.isSuccess ? devices.data.pages : []).flatMap((page) =>
      page.devices.map((device) => ({
        id: device.id,
        name: device.name,
        detail: device.serial ?? undefined,
        badge: device.proto,
      })),
    ),
  );

  const groupIndex = createPickerOptionIndex();
  const deviceIndex = createPickerOptionIndex();
  createEffect(
    () => groupOptions(),
    (options) => {
      groupIndex.remember(options);
    },
  );
  createEffect(
    () => deviceOptions(),
    (options) => {
      deviceIndex.remember(options);
    },
  );

  createEffect(
    () => assignments.data,
    (data) => {
      if (!data) return;
      groupIndex.remember(data.groups);
      deviceIndex.remember(data.devices);
    },
  );

  const groupPickerOptions = createMemo(() =>
    mergePickerOptions(groupOptions(), groupIds(), groupIndex.known()),
  );
  const devicePickerOptions = createMemo(() =>
    mergePickerOptions(deviceOptions(), selectedDeviceIds(), deviceIndex.known()),
  );
  const [message, setMessage] = createSignal<string | null>(null);
  const [confirmDelete, setConfirmDelete] = createSignal(false);

  let seededScriptId: string | undefined;
  createEffect(
    () => ({ scriptId: params.scriptId, data: assignments.data }),
    ({ scriptId, data }) => {
      const state: ScriptAssignmentSeed = {
        seededScriptId,
        dirty: assignmentsDirty(),
        groupIds: groupIds(),
        deviceIds: selectedDeviceIds(),
      };
      const next = seedScriptAssignments(state, scriptId, data);

      // A background refetch must not discard unsaved selection changes, but a
      // different script must reseed so script A's targets never leak to B.
      if (next === state) return;
      seededScriptId = next.seededScriptId;
      setGroupIds(new Set(next.groupIds));
      setSelectedDeviceIds(new Set(next.deviceIds));
      setAssignmentsDirty(next.dirty);
    },
  );

  const draft = createMemo<ScriptDraftValues | undefined>(() => {
    const value = script.data;

    if (!value) return undefined;

    return {
      name: value.script.name,
      description: value.script.description ?? "",
      language: value.script.language,
      body: value.body,
      runAs: value.script.runAs,
      timeoutSeconds: value.script.timeoutSeconds,
      environment: [...value.script.environment],
      trigger: value.script.trigger,
    };
  });

  const invalidate = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: enterpriseKeys.script(params.tenantId, params.scriptId) }),
      qc.invalidateQueries({
        queryKey: enterpriseKeys.scriptAssignments(params.tenantId, params.scriptId),
      }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.scripts(params.tenantId) }),
      qc.invalidateQueries({
        queryKey: enterpriseKeys.scriptExecutions(params.tenantId, params.scriptId, undefined),
      }),
    ]);
  };

  const reloadLatest = async () => {
    await script.refetch();
    guard.acceptLatest();
    setSeedEpoch((value) => value + 1);
  };

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (values: ScriptDraftValues) =>
      enterprise.patchScript(params.tenantId, params.scriptId, {
        ...values,
        description: values.description || null,
        environment: values.environment.filter((entry) => entry.name.trim()),
        expectedUpdatedAt: guard.expectedUpdatedAt(),
      }),
    onMutate: async (values) => {
      const environment = values.environment.filter((entry) => entry.name.trim());

      const patch = {
        name: values.name,
        description: values.description || null,
        language: values.language,
        runAs: values.runAs,
        timeoutSeconds: values.timeoutSeconds,
        environment,
        trigger: values.trigger,
      };

      const restores = await Promise.all([
        optimisticUpdate<ScriptDetail>(
          qc,
          enterpriseKeys.script(params.tenantId, params.scriptId),
          (current) => ({
            ...current,
            body: values.body,
            script: { ...current.script, ...patch },
          }),
        ),
        optimisticallyUpdateCollection(
          qc,
          enterpriseKeys.scripts(params.tenantId),
          "scripts",
          (rows: ScriptInfo[]) =>
            rows.map((row) => (row.id === params.scriptId ? { ...row, ...patch } : row)),
        ),
      ]);

      return combineRestores(restores);
    },
    onError: (error, _values, restore) => {
      restore?.();

      if (handleStaleWriteWithToast(error, { reload: invalidate })) {
        // The editor keeps its body and environment; the banner decides
        // whether to reload or overwrite.
        guard.markConflict();

        return;
      }
    },
    onSuccess: () => {
      guard.markSaved();
      toast.success("Script saved");
    },
    onSettled: () => void invalidate(),
  }));

  const saveAssignments = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => {
      const current = assignments.data ?? { devices: [], groups: [] };
      const currentGroups = new Set(current.groups.map((group) => group.id));
      const currentDevices = new Set(current.devices.map((device) => device.id));
      const nextGroups = groupIds();
      const nextDevices = selectedDeviceIds();

      return enterprise.patchScriptAssignments(params.tenantId, params.scriptId, {
        assign: {
          groups: [...nextGroups].flatMap((id) => {
            const groupId = GroupId.fromParam(id);
            return currentGroups.has(groupId) ? [] : [groupId];
          }),
          devices: [...nextDevices].flatMap((id) => {
            const deviceId = DeviceId.fromParam(id);
            return currentDevices.has(deviceId) ? [] : [deviceId];
          }),
        },
        unassign: {
          groups: [...currentGroups].filter((id) => !nextGroups.has(id)),
          devices: [...currentDevices].filter((id) => !nextDevices.has(id)),
        },
      });
    },
    onMutate: async () => {
      // Names come from the assignment payload, then the rows a picker has
      // loaded for anything only the local checkbox state knows about.
      const names = new Map<string, string>([
        ...[...groupIndex.known()].map(([id, option]) => [id, option.name] as const),
        ...[...deviceIndex.known()].map(([id, option]) => [id, option.name] as const),
      ]);

      const groupRelation = (ids: Set<string>) =>
        [...ids].map((id) => ({
          id: GroupId.fromParam(id),
          name: names.get(id) ?? id,
        }));

      const deviceRelation = (ids: Set<string>) =>
        [...ids].map((id) => ({
          id: DeviceId.fromParam(id),
          name: names.get(id) ?? id,
        }));

      return optimisticUpdate<ScriptAssignmentsResponse>(
        qc,
        enterpriseKeys.scriptAssignments(params.tenantId, params.scriptId),
        () => ({
          groups: groupRelation(groupIds()),
          devices: deviceRelation(selectedDeviceIds()),
        }),
      );
    },
    onError: (_error, _variables, restore) => restore?.(),
    onSuccess: () => {
      setAssignmentsDirty(false);
      toast.success("Assignments saved", {
        description: "Devices receive the profile on their next check-in.",
      });
    },
    onSettled: () => void invalidate(),
  }));

  const run = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.runScript(params.tenantId, params.scriptId, {}),
    onMutate: async () => {
      const now = new Date().toISOString();

      const restores = await Promise.all([
        optimisticUpdate<ScriptDetail>(
          qc,
          enterpriseKeys.script(params.tenantId, params.scriptId),
          (current) => ({
            ...current,
            script: { ...current.script, lastRunAt: now, lastRunStatus: "queued" },
          }),
        ),
        optimisticallyUpdateCollection(
          qc,
          enterpriseKeys.scripts(params.tenantId),
          "scripts",
          (rows: ScriptInfo[]) =>
            rows.map((row) =>
              row.id === params.scriptId
                ? { ...row, lastRunAt: now, lastRunStatus: "queued" as const }
                : row,
            ),
        ),
      ]);

      return combineRestores(restores);
    },
    onSuccess: (result) => {
      const skipped = result.targets.filter((target) => target.skippedReason);
      setMessage(
        `Queued ${result.queued} run${result.queued === 1 ? "" : "s"}${
          result.skipped > 0 ? `, skipped ${result.skipped}` : ""
        }.`,
      );

      if (skipped.length > 0)
        toast.warning("Some devices were skipped", {
          description: skipped
            .map((target) => `${target.deviceName}: ${target.skippedReason}`)
            .join("; "),
        });
      else
        toast.success("Run queued", { description: "Devices collect it on their next check-in." });
    },
    onError: (error, _variables, restore) => {
      restore?.();
      toastFailure("Could not queue the run", error, "Try again in a moment.");
    },
    // Run history rows are created server-side, so this is where they appear.
    onSettled: () => void invalidate(),
  }));

  const remove = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteScript(params.tenantId, params.scriptId),
    onMutate: () =>
      optimisticallyRemoveCollectionItems(qc, enterpriseKeys.scripts(params.tenantId), "scripts", [
        params.scriptId!,
      ]),
    onError: (_error, _variables, restore) => restore?.(),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: enterpriseKeys.scripts(params.tenantId) });
      toast.success("Script deleted");
      navigate(`/t/${params.tenantId}/scripts`);
    },
  }));

  const runs = () => [...(executions.data?.executions ?? [])];
  const assignedDevices = () => assignments.data?.devices ?? [];

  const runColumns = [
    {
      header: "Device",
      cell: (row: ScriptExecutionInfo) => (
        <span class="font-medium text-foreground">{row.deviceName}</span>
      ),
    },
    {
      header: "Trigger",
      cell: (row: ScriptExecutionInfo) => (
        <span class="text-muted-foreground">{scriptTriggerLabel(row.trigger)}</span>
      ),
    },
    {
      header: "Status",
      cell: (row: ScriptExecutionInfo) => (
        <Badge variant={statusVariant(row.status)}>{row.status}</Badge>
      ),
    },
    {
      header: "Exit",
      cell: (row: ScriptExecutionInfo) => (
        <span class="tabular-nums text-muted-foreground">{row.exitCode ?? "—"}</span>
      ),
    },
    {
      header: "Duration",
      cell: (row: ScriptExecutionInfo) => (
        <span class="tabular-nums text-muted-foreground">
          {row.durationMs === null || row.durationMs === undefined
            ? "—"
            : `${(row.durationMs / 1000).toFixed(1)}s`}
        </span>
      ),
    },
    {
      header: "When",
      cell: (row: ScriptExecutionInfo) => (
        <TimeHoverCard
          label="Run started"
          value={row.createdAt}
          focusable={false}
          class="w-auto whitespace-nowrap text-xs text-muted-foreground"
        />
      ),
    },
    {
      header: "Output",
      cell: (row: ScriptExecutionInfo) => (
        <details class="max-w-xl">
          <summary class="inline-flex cursor-pointer list-none items-center gap-1 text-xs text-muted-foreground transition-colors duration-140 ease-swift hover:text-foreground">
            {row.stdout || row.stderr ? "View output" : "No output"}
            <span class="disclosure-chevron">
              <ChevronDown class="size-3 shrink-0" />
            </span>
          </summary>
          <div class="mt-2 space-y-2">
            <div class="flex gap-2">
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => void copyToClipboard(outputFor(row), "Script output")}
              >
                Copy
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() =>
                  downloadText(
                    `script-${row.scriptId}-${row.deviceId}-${row.id}.log`,
                    outputFor(row),
                  )
                }
              >
                Download
              </Button>
            </div>
            <Show when={row.stdoutTruncated || row.stderrTruncated}>
              <p class="text-xs text-muted-foreground">
                Output was capped at 64 KiB per stream before storage.
              </p>
            </Show>
            <pre class="max-h-80 overflow-auto rounded-md border border-border bg-surface p-3 font-mono text-xs leading-relaxed text-foreground">
              {outputFor(row)}
            </pre>
          </div>
        </details>
      ),
    },
  ];

  return (
    <Show when={can("scripts.read")} fallback={<AccessDenied />}>
      <Page>
        <Show
          when={script.data}
          fallback={
            <Show
              when={script.isError}
              fallback={
                <div class="h-64 animate-pulse rounded-lg border border-border bg-surface" />
              }
            >
              <QueryError error={script.error} onRetry={() => void script.refetch()} />
            </Show>
          }
        >
          {(detail) => (
            <>
              <Show when={guard.conflict()}>
                <StaleWriteBanner
                  reloading={script.isFetching}
                  onReload={() => void reloadLatest()}
                  onKeepMine={() => guard.acceptLatest()}
                />
              </Show>
              <PageHeader
                title={detail().script.name}
                description={
                  detail().script.description ||
                  "Scripts execute arbitrary code on managed devices."
                }
                meta={
                  <>
                    <Badge variant="outline">
                      {scriptTriggerLabel(detail().script.trigger.type)}
                    </Badge>
                    <span class="font-mono text-xs text-muted-foreground">
                      {detail().script.language} · {detail().script.runAs}
                    </span>
                    <span class="text-muted-foreground">
                      {detail().script.assignedDeviceCount} device
                      {detail().script.assignedDeviceCount === 1 ? "" : "s"}
                    </span>
                  </>
                }
                actions={
                  <Show when={writable()}>
                    <div class="flex items-center gap-2">
                      <Button
                        disabled={run.isPending || !detail().script.enabled}
                        onClick={() => run.mutate()}
                      >
                        {run.isPending ? "Queueing…" : "Run on assigned devices"}
                      </Button>
                      <Button variant="outline" onClick={() => setConfirmDelete(true)}>
                        Delete
                      </Button>
                    </div>
                  </Show>
                }
              />

              <Show when={!writable()}>
                <ReadOnlyNotice />
              </Show>

              <Show when={message()}>
                <p role="status" class="text-xs text-muted-foreground">
                  {message()}
                </p>
              </Show>

              <div
                class="grid gap-5 lg:grid-cols-(--script-grid) lg:items-start"
                style={{ "--script-grid": "minmax(0,1fr) 360px" }}
              >
                <div class="space-y-5">
                  <Panel title="Script" description="Changing the body re-delivers the profile.">
                    <Show
                      when={writable()}
                      fallback={
                        <pre class="overflow-auto rounded-md border border-border bg-surface p-3 font-mono text-xs leading-relaxed">
                          {detail().body}
                        </pre>
                      }
                    >
                      <Show keyed when={`${params.scriptId}:${seedEpoch()}`}>
                        {(_identity) => (
                          <ScriptEditor
                            identity={params.scriptId}
                            initial={draft()}
                            submitLabel="Save script"
                            saving={save.isPending}
                            error={save.error}
                            disabled={!detail().script.enabled}
                            onSubmit={(values) => save.mutate(values)}
                          />
                        )}
                      </Show>
                    </Show>
                  </Panel>

                  <Panel
                    title="Run history"
                    description="Output is redacted and capped before it is stored."
                    actions={
                      <select
                        class="h-8 rounded-md border border-input bg-transparent px-2 text-xs text-foreground"
                        value={deviceFilter()}
                        onChange={(event) => setDeviceFilter(event.currentTarget.value)}
                      >
                        <option value="">All devices</option>
                        <For each={assignedDevices()}>
                          {(device) => <option value={device.id}>{device.name}</option>}
                        </For>
                      </select>
                    }
                  >
                    <Show
                      when={executions.isSuccess}
                      fallback={<div class="h-32 animate-pulse rounded-md bg-surface" />}
                    >
                      <DataTable<ScriptExecutionInfo>
                        rows={runs()}
                        columns={runColumns}
                        caption="Script run history"
                        empty={
                          <p class="text-xs text-muted-foreground">
                            No runs yet. Run the script, or wait for its trigger to fire on a
                            device.
                          </p>
                        }
                      />
                    </Show>
                  </Panel>
                </div>

                <div class="space-y-5">
                  <Panel
                    title="Assignments"
                    description="A device receives the script when it matches any assignment."
                  >
                    <Show when={writable()} fallback={<AssignmentsReadOnly />}>
                      <div class="space-y-4">
                        <div>
                          <p class="mb-2 text-xs font-medium text-foreground">Groups</p>
                          <Show
                            when={groupPickerOpen()}
                            fallback={
                              <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                                <p class="text-xs text-muted-foreground">
                                  Load the group list to assign this script.
                                </p>
                                <Button
                                  size="xs"
                                  variant="outline"
                                  disabled={!writable()}
                                  onClick={() => setGroupPickerOpen(true)}
                                >
                                  Load groups
                                </Button>
                              </div>
                            }
                          >
                            <PagedPicker
                              options={groupPickerOptions()}
                              total={groups.data?.pages.at(-1)?.total}
                              search={groupSearch()}
                              onSearch={setGroupSearch}
                              label="Search groups"
                              placeholder="Search groups…"
                              loading={groups.isPending}
                              fetching={groups.isFetching}
                              error={groupOptions().length === 0 ? groups.error : undefined}
                              onRetry={() => void groups.refetch()}
                              hasMore={groups.hasNextPage}
                              loadingMore={groups.isFetchingNextPage}
                              loadMoreError={groups.isFetchNextPageError}
                              onLoadMore={() => {
                                if (groups.hasNextPage && !groups.isFetchingNextPage)
                                  void groups.fetchNextPage().catch(() => {});
                              }}
                              viewportHeight={208}
                              rowHeight={30}
                              empty={
                                <p class="px-2.5 py-3 text-xs text-muted-foreground">
                                  No groups match that search.
                                </p>
                              }
                              emptyIdle={
                                <p class="px-2.5 py-3 text-xs text-muted-foreground">
                                  No groups yet.
                                </p>
                              }
                            >
                              {(option) => (
                                <label class="flex cursor-pointer items-center gap-2 px-2.5 text-xs">
                                  <Checkbox
                                    checked={groupIds().has(option.id)}
                                    onCheckedChange={(checked) =>
                                      setGroupIds((current) => {
                                        const next = new Set(current);
                                        setAssignmentsDirty(true);

                                        if (checked === true) next.add(option.id);
                                        else next.delete(option.id);

                                        return next;
                                      })
                                    }
                                  />
                                  <span class="truncate">{option.name}</span>
                                </label>
                              )}
                            </PagedPicker>
                          </Show>
                        </div>
                        <div>
                          <p class="mb-2 text-xs font-medium text-foreground">Devices</p>
                          <Show
                            when={devicePickerOpen()}
                            fallback={
                              <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                                <p class="text-xs text-muted-foreground">
                                  Load the device list to assign this script.
                                </p>
                                <Button
                                  size="xs"
                                  variant="outline"
                                  disabled={!writable()}
                                  onClick={() => setDevicePickerOpen(true)}
                                >
                                  Load devices
                                </Button>
                              </div>
                            }
                          >
                            <PagedPicker
                              options={devicePickerOptions()}
                              total={devices.data?.pages.at(-1)?.total}
                              search={deviceSearch()}
                              onSearch={setDeviceSearch}
                              label="Search devices"
                              placeholder="Search devices…"
                              loading={devices.isPending}
                              fetching={devices.isFetching}
                              error={deviceOptions().length === 0 ? devices.error : undefined}
                              onRetry={() => void devices.refetch()}
                              hasMore={devices.hasNextPage}
                              loadingMore={devices.isFetchingNextPage}
                              loadMoreError={devices.isFetchNextPageError}
                              onLoadMore={() => {
                                if (devices.hasNextPage && !devices.isFetchingNextPage)
                                  void devices.fetchNextPage().catch(() => {});
                              }}
                              viewportHeight={240}
                              rowHeight={30}
                              empty={
                                <p class="px-2.5 py-3 text-xs text-muted-foreground">
                                  No devices match that search.
                                </p>
                              }
                              emptyIdle={
                                <p class="px-2.5 py-3 text-xs text-muted-foreground">
                                  No devices enrolled yet.
                                </p>
                              }
                            >
                              {(option) => (
                                <label class="flex cursor-pointer items-center gap-2 px-2.5 text-xs">
                                  <Checkbox
                                    checked={selectedDeviceIds().has(option.id)}
                                    onCheckedChange={(checked) =>
                                      setSelectedDeviceIds((current) => {
                                        const next = new Set(current);
                                        setAssignmentsDirty(true);

                                        if (checked === true) next.add(option.id);
                                        else next.delete(option.id);

                                        return next;
                                      })
                                    }
                                  />
                                  <span class="truncate">{option.name}</span>
                                </label>
                              )}
                            </PagedPicker>
                          </Show>
                        </div>
                        <Button
                          disabled={saveAssignments.isPending}
                          onClick={() => saveAssignments.mutate()}
                        >
                          {saveAssignments.isPending ? "Saving…" : "Save assignments"}
                        </Button>
                        <Show when={saveAssignments.error}>
                          <ErrorText error={saveAssignments.error} />
                        </Show>
                      </div>
                    </Show>
                  </Panel>

                  <Panel title="Delivery">
                    <dl class="space-y-2 text-xs leading-relaxed">
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Apple</dt>
                        <dd class="text-right">Profile + mattraxd</dd>
                      </div>
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Windows</dt>
                        <dd class="text-right">mattraxd</dd>
                      </div>
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Android</dt>
                        <dd class="text-right text-muted-foreground">Unsupported</dd>
                      </div>
                    </dl>
                    <p class="mt-3 text-xs leading-relaxed text-muted-foreground">
                      Manual runs expire after 24 hours if the device never collects them. Results
                      are retained for 30 days.
                    </p>
                  </Panel>

                  <Panel title="Details">
                    <dl class="space-y-2 text-xs">
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Timeout</dt>
                        <dd class="tabular-nums">{detail().script.timeoutSeconds}s</dd>
                      </div>
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Environment</dt>
                        <dd>{detail().script.environment.length} variable(s)</dd>
                      </div>
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Created</dt>
                        <dd>
                          <TimeHoverCard
                            label="Created"
                            value={detail().script.createdAt}
                            display="local"
                            class="w-auto text-right"
                          />
                        </dd>
                      </div>
                      <div class="flex justify-between gap-3">
                        <dt class="text-muted-foreground">Updated</dt>
                        <dd>
                          <TimeHoverCard
                            label="Updated"
                            value={detail().script.updatedAt}
                            display="local"
                            class="w-auto text-right"
                          />
                        </dd>
                      </div>
                    </dl>
                  </Panel>
                </div>
              </div>

              <ConfirmDialog
                open={confirmDelete()}
                onOpenChange={setConfirmDelete}
                title={`Delete ${detail().script.name}?`}
                description="The script, its assignments and its run history are removed. This cannot be undone."
                confirmLabel="Delete script"
                destructive
                pending={remove.isPending}
                error={remove.error}
                onConfirm={() => remove.mutate()}
              />
            </>
          )}
        </Show>
      </Page>
    </Show>
  );
}

/** Assignment summary for read-only members. */
function AssignmentsReadOnly() {
  const params = useParams();

  const assignments = useQuery(() =>
    enterpriseQueries.scriptAssignments(params.tenantId, params.scriptId),
  );

  return (
    <Show
      when={(assignments.data?.groups.length ?? 0) + (assignments.data?.devices.length ?? 0) > 0}
      fallback={<p class="text-xs text-muted-foreground">Not assigned to any target.</p>}
    >
      <div class="space-y-3 text-xs">
        <div>
          <p class="text-xs uppercase tracking-widest text-muted-foreground">Groups</p>
          <p>{assignments.data?.groups.map((group) => group.name).join(", ") || "None"}</p>
        </div>
        <div>
          <p class="text-xs uppercase tracking-widest text-muted-foreground">Devices</p>
          <p>{assignments.data?.devices.map((device) => device.name).join(", ") || "None"}</p>
        </div>
      </div>
    </Show>
  );
}
