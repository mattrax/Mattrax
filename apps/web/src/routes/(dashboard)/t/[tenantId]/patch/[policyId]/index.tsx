import { ApplicationId, DeviceId, GroupId } from "@mattrax/crypto";
import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/solid-query";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import {
  Page,
  PageHeader,
  Panel,
  QueryError,
} from "~/components/mdm/common";
import PagedPicker, {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import type { PickerOption } from "~/components/mdm/paged-picker";
import { Badge, Button, Input, Label, NativeSelect } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { toast, toastFailure } from "~/components/toast";
import { enterprise, enterpriseKeys, enterpriseQueries } from "~/lib/enterprise";
import type { PatchPolicyDetail } from "~/lib/enterprise";
import {
  PATCH_POLICY_ACTIONS,
  PATCH_POLICY_ACTION_LABELS,
  PATCH_POLICY_DELIVERIES,
  PATCH_POLICY_DELIVERY_LABELS,
  patchPolicyProblem,
} from "@mattrax/enterprise-domain/client";
import { useNavigate } from "~/lib/navigation";
import { AccessDenied, useCan } from "~/lib/permissions";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { routes } from "~/lib/routes";

type Draft = {
  name: string;
  applicationId: string;
  minimumVersion: string;
  targetVersion: string;
  action: (typeof PATCH_POLICY_ACTIONS)[number];
  delivery: (typeof PATCH_POLICY_DELIVERIES)[number];
  deferralDays: string;
  deadlineDays: string;
  retryLimit: string;
  priority: string;
  enabled: boolean;
  allowDowngrade: boolean;
  patchUnknown: boolean;
};

type Assignment = {
  targetType: "device" | "group";
  targetId: string;
  mode: "include" | "exclude";
  name: string;
};

const emptyDraft = (): Draft => ({
  name: "",
  applicationId: "",
  minimumVersion: "",
  targetVersion: "",
  action: "enforce",
  delivery: "automatic",
  deferralDays: "0",
  deadlineDays: "7",
  retryLimit: "2",
  priority: "0",
  enabled: true,
  allowDowngrade: false,
  patchUnknown: false,
});

const draftFrom = (detail: PatchPolicyDetail): Draft => ({
  name: detail.policy.name,
  applicationId: detail.policy.applicationId,
  minimumVersion: detail.policy.minimumVersion ?? "",
  targetVersion: detail.policy.targetVersion ?? "",
  action: detail.policy.action,
  delivery: detail.policy.delivery,
  deferralDays: String(detail.policy.deferralDays),
  deadlineDays: String(detail.policy.deadlineDays),
  retryLimit: String(detail.policy.retryLimit),
  priority: String(detail.policy.priority),
  enabled: detail.policy.enabled,
  allowDowngrade: detail.policy.allowDowngrade,
  patchUnknown: detail.policy.patchUnknown,
});

const settled = <T,>(query: { readonly isSuccess: boolean; readonly data: T | undefined }) =>
  query.isSuccess ? query.data : undefined;

const numberOr = (value: string, fallback: number) => {
  const parsed = Number(value);

  return Number.isFinite(parsed) ? parsed : fallback;
};

const stateTone = (state: string) => {
  if (state === "current") return "success";
  if (state === "below-minimum") return "destructive";
  if (state === "update-available") return "warning";

  return "outline";
};

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const policyId = args.params.policyId;

    return preloadPageWithPermissions(
      args,
      policyId && policyId !== "new"
        ? [
            {
              permission: "applications.read" as const,
              load: () =>
                queryClient.ensureQueryData(
                  enterpriseQueries.patchPolicy(args.params.tenantId, policyId),
                ),
            },
          ]
        : [],
    );
  },
};

export default function PatchPolicyPage() {
  const { can } = useCan();

  return (
    <Show when={can("applications.read")} fallback={<AccessDenied />}>
      <PatchPolicyEditor />
    </Show>
  );
}

function PatchPolicyEditor() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("applications.write");
  const isNew = () => params.policyId === "new";

  const detail = useQuery(() => {
    const options = enterpriseQueries.patchPolicy(
      params.tenantId,
      isNew() ? "" : params.policyId,
    );

    return { ...options, enabled: options.enabled && !isNew() };
  });
  const applications = useQuery(() => ({
    ...enterpriseQueries.applications(params.tenantId, { limit: 200 }),
    enabled: isNew() && can("applications.read"),
  }));

  const [draft, setDraft] = createSignal<Draft>(emptyDraft());
  const [assignments, setAssignments] = createSignal<Assignment[]>([]);
  const [error, setError] = createSignal<string | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [queuing, setQueuing] = createSignal(false);
  const [confirmDelete, setConfirmDelete] = createSignal(false);

  createEffect(
    () => settled(detail),
    (data) => {
      if (!data) return;

      setDraft(draftFrom(data));
      setAssignments(
        data.assignments.map((assignment) => ({
          targetType: assignment.targetType,
          targetId: assignment.targetId,
          mode: assignment.mode,
          name: assignment.name,
        })),
      );
    },
  );

  const applicationOptions = createMemo(() => {
    const result = settled(applications);

    return result?.applications ?? [];
  });

  const selectedApplication = createMemo(() =>
    applicationOptions().find((application) => application.id === draft().applicationId),
  );

  const [pickerType, setPickerType] = createSignal<"device" | "group">("device");
  const [pickerSearch, setPickerSearch] = createSignal("");
  const [pickerTarget, setPickerTarget] = createSignal("");
  const [pickerMode, setPickerMode] = createSignal<"include" | "exclude">("include");
  const pickerTerm = createDebouncedSignal(pickerSearch);
  const devices = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDevices(params.tenantId, {
      q: pickerTerm(),
      view: "options",
      limit: 50,
    }),
    enabled: writable() && pickerType() === "device",
  }));
  const groups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, {
      q: pickerTerm(),
      limit: 50,
    }),
    enabled: writable() && pickerType() === "group",
  }));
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
  const groupOptions = createMemo(() =>
    (groups.isSuccess ? groups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({ id: group.id, name: group.name, badge: group.kind })),
    ),
  );
  const pickerIndex = createPickerOptionIndex();
  createEffect(
    () => [...deviceOptions(), ...groupOptions()],
    (options) => {
      pickerIndex.remember(options);
    },
  );
  const pickerOptions = createMemo(() =>
    mergePickerOptions(
      pickerType() === "device" ? deviceOptions() : groupOptions(),
      new Set(pickerTarget() ? [pickerTarget()] : []),
      pickerIndex.known(),
    ),
  );
  const pickerTotal = () =>
    pickerType() === "device"
      ? devices.data?.pages.at(-1)?.total
      : groups.data?.pages.at(-1)?.total;
  const pickerLoading = () =>
    pickerType() === "device" ? devices.isPending : groups.isPending;
  const pickerFetching = () =>
    pickerType() === "device" ? devices.isFetching : groups.isFetching;
  const pickerHasMore = () =>
    pickerType() === "device" ? devices.hasNextPage : groups.hasNextPage;
  const pickerLoadingMore = () =>
    pickerType() === "device" ? devices.isFetchingNextPage : groups.isFetchingNextPage;

  const addAssignment = () => {
    const targetId = pickerTarget();

    if (!targetId) return;

    const option = pickerOptions().find((entry) => entry.id === targetId);

    setAssignments((current) => [
      ...current.filter(
        (assignment) =>
          !(assignment.targetType === pickerType() && assignment.targetId === targetId),
      ),
      {
        targetType: pickerType(),
        targetId,
        mode: pickerMode(),
        name: option?.name ?? targetId,
      },
    ]);
    setPickerTarget("");
  };

  const removeAssignment = (targetType: string, targetId: string) =>
    setAssignments((current) =>
      current.filter(
        (assignment) =>
          !(assignment.targetType === targetType && assignment.targetId === targetId),
      ),
    );

  const payload = () => ({
    name: draft().name,
    minimumVersion: draft().minimumVersion.trim() || null,
    targetVersion: draft().targetVersion.trim() || null,
    allowDowngrade: draft().allowDowngrade,
    patchUnknown: draft().patchUnknown,
    delivery: draft().delivery,
    action: draft().action,
    deferralDays: numberOr(draft().deferralDays, 0),
    deadlineDays: numberOr(draft().deadlineDays, 7),
    retryLimit: numberOr(draft().retryLimit, 2),
    priority: numberOr(draft().priority, 0),
    enabled: draft().enabled,
    assignments: assignments().map((assignment) => ({
      targetType: assignment.targetType,
      targetId:
        assignment.targetType === "device"
          ? DeviceId.fromParam(assignment.targetId)
          : GroupId.fromParam(assignment.targetId),
      mode: assignment.mode,
    })),
  });

  const save = async () => {
    if (!writable()) return;

    const problem = patchPolicyProblem({
      name: draft().name,
      minimumVersion: draft().minimumVersion,
      targetVersion: draft().targetVersion,
      action: draft().action,
      delivery: draft().delivery,
      deferralDays: numberOr(draft().deferralDays, 0),
      deadlineDays: numberOr(draft().deadlineDays, 7),
      retryLimit: numberOr(draft().retryLimit, 2),
      priority: numberOr(draft().priority, 0),
      assignmentCount: assignments().length,
    });

    if (problem) {
      setError(problem);
      return;
    }

    if (isNew() && !draft().applicationId) {
      setError("Choose the catalogue application this policy patches.");
      return;
    }

    setError(null);
    setSaving(true);

    try {
      if (isNew()) {
        const created = await enterprise.createPatchPolicy(params.tenantId, {
          ...payload(),
          applicationId: ApplicationId.fromParam(draft().applicationId),
        });

        toast.success("Patch policy created");
        await qc.invalidateQueries({ queryKey: enterpriseKeys.patchPolicies(params.tenantId) });
        navigate(routes.tenant(params.tenantId).patchPolicy(created.id));
        return;
      }

      await enterprise.patchPatchPolicy(params.tenantId, params.policyId, {
        ...payload(),
        expectedUpdatedAt: settled(detail)?.policy.updatedAt,
      });
      toast.success("Patch policy saved");
      await Promise.all([
        qc.invalidateQueries({ queryKey: enterpriseKeys.patchPolicies(params.tenantId) }),
        qc.invalidateQueries({
          queryKey: enterpriseKeys.patchPolicy(params.tenantId, params.policyId),
        }),
      ]);
    } catch (cause) {
      toastFailure("Could not save the patch policy", cause, "Try again in a moment.");
    } finally {
      setSaving(false);
    }
  };

  const queue = async () => {
    if (!writable() || isNew()) return;

    setQueuing(true);

    try {
      const result = await enterprise.queuePatchPolicyUpdates(
        params.tenantId,
        params.policyId,
        {},
      );

      toast.success(
        "Patch queue updated",
        {
          description:
            String(result.queued) +
            " queued, " +
            String(result.deferred) +
            " deferred, " +
            String(result.notified) +
            " notified." +
            (result.message ? " " + result.message : ""),
        },
      );
      await Promise.all([
        qc.invalidateQueries({ queryKey: enterpriseKeys.patchPolicies(params.tenantId) }),
        qc.invalidateQueries({
          queryKey: enterpriseKeys.patchPolicy(params.tenantId, params.policyId),
        }),
      ]);
    } catch (cause) {
      toastFailure("Could not queue updates", cause, "Try again in a moment.");
    } finally {
      setQueuing(false);
    }
  };

  const remove = async () => {
    if (!writable() || isNew()) return;

    try {
      await enterprise.deletePatchPolicy(params.tenantId, params.policyId);
      toast.success("Patch policy deleted");
      await qc.invalidateQueries({ queryKey: enterpriseKeys.patchPolicies(params.tenantId) });
      navigate(routes.tenant(params.tenantId).patchPolicies());
    } catch (cause) {
      toastFailure("Could not delete the patch policy", cause, "Try again in a moment.");
    } finally {
      setConfirmDelete(false);
    }
  };

  const current = () => settled(detail);

  return (
    <Page>
      <PageHeader
        title={isNew() ? "New patch policy" : (current()?.policy.name ?? "Patch policy")}
        description="Choose the catalogue app, the version it should run, and what happens when a device falls behind."
        actions={
          <Show when={writable()}>
            <div class="flex items-center gap-2">
              <Button variant="outline" onClick={() => void save()} disabled={saving()}>
                {saving() ? "Saving…" : "Save"}
              </Button>
              <Show when={!isNew()}>
                <Button variant="outline" onClick={() => void queue()} disabled={queuing()}>
                  {queuing() ? "Queueing…" : "Queue updates"}
                </Button>
                <Button variant="ghost" onClick={() => setConfirmDelete(true)}>
                  Delete
                </Button>
              </Show>
            </div>
          </Show>
        }
      />

      <Show when={detail.isError}>
        <QueryError error={detail.error} onRetry={() => void detail.refetch()} />
      </Show>

      <Show when={!isNew() && !current()} fallback={null}>
        <div class="h-40 animate-pulse rounded-xl bg-muted/40" />
      </Show>

      <div class="grid gap-3 lg:grid-cols-[minmax(0,1fr)_360px]">
        <div class="space-y-3">
          <Panel title="Target">
            <div class="grid gap-3 sm:grid-cols-2">
              <div class="sm:col-span-2">
                <Label for="patch-name">Name</Label>
                <Input
                  id="patch-name"
                  value={draft().name}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, name: event.currentTarget.value }))
                  }
                  placeholder="Chrome 121 rollout"
                />
              </div>

              <div class="sm:col-span-2">
                <Label for="patch-application">Application</Label>
                <Show
                  when={isNew()}
                  fallback={
                    <p class="mt-1 text-sm text-foreground">
                      {current()?.policy.applicationName ?? "—"}
                    </p>
                  }
                >
                  <NativeSelect
                    id="patch-application"
                    value={draft().applicationId}
                    onChange={(event) =>
                      setDraft((value) => ({
                        ...value,
                        applicationId: event.currentTarget.value,
                      }))
                    }
                  >
                    <option value="">Choose an application…</option>
                    <For each={applicationOptions()}>
                      {(application) => (
                        <option value={application.id}>
                          {application.name} ({application.platform})
                        </option>
                      )}
                    </For>
                  </NativeSelect>
                </Show>
                <Show when={selectedApplication()}>
                  {(application) => (
                    <p class="mt-1 text-xs text-muted-foreground">
                      {application().platform} · {application().bundleId ?? "no bundle id"} · newest
                      installer {application().version ?? "unknown"}
                    </p>
                  )}
                </Show>
              </div>

              <div>
                <Label for="patch-target">Target version</Label>
                <Input
                  id="patch-target"
                  value={draft().targetVersion}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, targetVersion: event.currentTarget.value }))
                  }
                  placeholder="121.0"
                />
                <p class="mt-1 text-xs text-muted-foreground">
                  Leave empty to follow the newest catalogue installer.
                </p>
              </div>
              <div>
                <Label for="patch-minimum">Minimum version</Label>
                <Input
                  id="patch-minimum"
                  value={draft().minimumVersion}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, minimumVersion: event.currentTarget.value }))
                  }
                  placeholder="120.0"
                />
                <p class="mt-1 text-xs text-muted-foreground">
                  Devices below this are a policy breach even before the target.
                </p>
              </div>
            </div>
          </Panel>

          <Panel title="Delivery">
            <div class="grid gap-3 sm:grid-cols-2">
              <div>
                <Label for="patch-action">When a device is behind</Label>
                <NativeSelect
                  id="patch-action"
                  value={draft().action}
                  onChange={(event) =>
                    setDraft((value) => ({
                      ...value,
                      action: event.currentTarget.value as Draft["action"],
                    }))
                  }
                >
                  <For each={PATCH_POLICY_ACTIONS}>
                    {(action) => (
                      <option value={action}>{PATCH_POLICY_ACTION_LABELS[action]}</option>
                    )}
                  </For>
                </NativeSelect>
              </div>
              <div>
                <Label for="patch-delivery">Delivery</Label>
                <NativeSelect
                  id="patch-delivery"
                  value={draft().delivery}
                  onChange={(event) =>
                    setDraft((value) => ({
                      ...value,
                      delivery: event.currentTarget.value as Draft["delivery"],
                    }))
                  }
                >
                  <For each={PATCH_POLICY_DELIVERIES}>
                    {(delivery) => (
                      <option value={delivery}>{PATCH_POLICY_DELIVERY_LABELS[delivery]}</option>
                    )}
                  </For>
                </NativeSelect>
              </div>
              <div>
                <Label for="patch-deferral">Deferral (days)</Label>
                <Input
                  id="patch-deferral"
                  type="number"
                  min="0"
                  max="365"
                  value={draft().deferralDays}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, deferralDays: event.currentTarget.value }))
                  }
                />
              </div>
              <div>
                <Label for="patch-deadline">Update deadline (days)</Label>
                <Input
                  id="patch-deadline"
                  type="number"
                  min="1"
                  max="365"
                  value={draft().deadlineDays}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, deadlineDays: event.currentTarget.value }))
                  }
                />
              </div>
              <div>
                <Label for="patch-retries">Retry limit</Label>
                <Input
                  id="patch-retries"
                  type="number"
                  min="0"
                  max="10"
                  value={draft().retryLimit}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, retryLimit: event.currentTarget.value }))
                  }
                />
              </div>
              <div>
                <Label for="patch-priority">Priority</Label>
                <Input
                  id="patch-priority"
                  type="number"
                  value={draft().priority}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, priority: event.currentTarget.value }))
                  }
                />
              </div>
            </div>

            <div class="mt-3 space-y-2 text-sm">
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={draft().enabled}
                  onChange={(event) =>
                    setDraft((value) => ({ ...value, enabled: event.currentTarget.checked }))
                  }
                />
                Policy enabled
              </label>
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={draft().allowDowngrade}
                  onChange={(event) =>
                    setDraft((value) => ({ ...value, allowDowngrade: event.currentTarget.checked }))
                  }
                />
                Allow installing the target over a newer build
              </label>
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={draft().patchUnknown}
                  onChange={(event) =>
                    setDraft((value) => ({ ...value, patchUnknown: event.currentTarget.checked }))
                  }
                />
                Update devices that do not report a version
              </label>
            </div>

            <Show when={current()?.capability}>
              {(capability) => (
                <div class="mt-3 rounded-lg border border-border bg-muted/30 p-3 text-xs">
                  <p class="font-medium text-foreground">{capability().label}</p>
                  <p class="mt-1 text-muted-foreground">{capability().detail}</p>
                </div>
              )}
            </Show>

            <Show when={error()}>
              {(message) => <p class="mt-3 text-sm text-destructive">{message()}</p>}
            </Show>
          </Panel>

          <Panel
            title="Devices"
            description="Compliance is computed from each device's latest installed-application inventory."
            actions={
              <Show when={current()}>
                {(data) => (
                  <div class="flex flex-wrap gap-1.5 text-xs">
                    <Badge variant="outline">{data().policy.counts.total} in scope</Badge>
                    <Badge variant="outline">{data().policy.counts.current} current</Badge>
                    <Badge variant="outline">{data().policy.counts.belowMinimum} below min</Badge>
                  </div>
                )}
              </Show>
            }
          >
            <Show
              when={(current()?.devices.length ?? 0) > 0}
              fallback={
                <p class="text-sm text-muted-foreground">
                  No devices are in this policy's scope yet. Add a device or group assignment.
                </p>
              }
            >
              <div class="overflow-x-auto">
                <table class="w-full text-left text-sm">
                  <thead class="text-xs text-muted-foreground">
                    <tr>
                      <th class="py-2 pr-3 font-medium">Device</th>
                      <th class="py-2 pr-3 font-medium">Reported</th>
                      <th class="py-2 pr-3 font-medium">State</th>
                      <th class="py-2 font-medium">Update</th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={current()?.devices ?? []}>
                      {(device) => (
                        <tr class="border-t border-border/60">
                          <td class="py-2 pr-3">
                            <a
                              class="font-medium hover:underline"
                              href={routes.tenant(params.tenantId).device(device.deviceId)}
                            >
                              {device.deviceName}
                            </a>
                            <span class="ml-2 text-xs text-muted-foreground">
                              {device.osEdition ?? device.platform}
                            </span>
                          </td>
                          <td class="py-2 pr-3 text-muted-foreground">
                            {device.reportedVersion ?? "not reported"}
                          </td>
                          <td class="py-2 pr-3">
                            <Badge variant={stateTone(device.state)}>{device.stateLabel}</Badge>
                          </td>
                          <td class="py-2 text-xs text-muted-foreground">
                            {device.update
                              ? device.update.status +
                                " · " +
                                String(device.update.attemptCount) +
                                " attempt(s) · due " +
                                new Date(device.update.deadline).toLocaleDateString()
                              : "—"}
                          </td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
              <Show when={current()?.truncated}>
                <p class="mt-2 text-xs text-muted-foreground">
                  Showing the first 500 devices in scope.
                </p>
              </Show>
            </Show>
          </Panel>
        </div>

        <Panel title="Assignments" description="The policy applies only to included devices and groups.">
          <Show when={writable()}>
            <div class="space-y-2">
              <div class="flex gap-2">
                <NativeSelect
                  value={pickerType()}
                  onChange={(event) => {
                    setPickerType(event.currentTarget.value as "device" | "group");
                    setPickerTarget("");
                  }}
                >
                  <option value="device">Devices</option>
                  <option value="group">Groups</option>
                </NativeSelect>
                <NativeSelect
                  value={pickerMode()}
                  onChange={(event) =>
                    setPickerMode(event.currentTarget.value as "include" | "exclude")
                  }
                >
                  <option value="include">Include</option>
                  <option value="exclude">Exclude</option>
                </NativeSelect>
              </div>
              <PagedPicker
                label={pickerType() === "device" ? "Search devices" : "Search groups"}
                search={pickerSearch()}
                onSearch={setPickerSearch}
                options={pickerOptions()}
                total={pickerTotal()}
                loading={pickerLoading()}
                fetching={pickerFetching()}
                hasMore={Boolean(pickerHasMore())}
                loadingMore={pickerLoadingMore()}
                onLoadMore={() => {
                  if (pickerType() === "device") void devices.fetchNextPage();
                  else void groups.fetchNextPage();
                }}
                viewportHeight={180}
              >
                {(option: PickerOption) => (
                  <label class="flex cursor-pointer items-center gap-2 px-2 py-1.5">
                    <input
                      type="radio"
                      name="patch-target"
                      checked={pickerTarget() === option.id}
                      onChange={() => setPickerTarget(option.id)}
                    />
                    <span class="min-w-0 flex-1 truncate">{option.name}</span>
                    <Show when={option.badge}>
                      <span class="text-xs text-muted-foreground">{option.badge}</span>
                    </Show>
                  </label>
                )}
              </PagedPicker>
              <Button size="sm" variant="outline" onClick={addAssignment} disabled={!pickerTarget()}>
                Add {pickerMode() === "exclude" ? "exclusion" : "assignment"}
              </Button>
            </div>
          </Show>

          <div class="mt-3 space-y-1.5">
            <Show
              when={assignments().length > 0}
              fallback={<p class="text-sm text-muted-foreground">No assignments yet.</p>}
            >
              <For each={assignments()}>
                {(assignment) => (
                  <div class="flex items-center justify-between gap-2 rounded-md border border-border/60 px-2 py-1.5 text-sm">
                    <span class="min-w-0 truncate">
                      <span class="text-xs text-muted-foreground">
                        {assignment.targetType === "device" ? "Device" : "Group"}
                      </span>{" "}
                      {assignment.name}
                      <Show when={assignment.mode === "exclude"}>
                        <Badge class="ml-2" variant="outline">
                          exclude
                        </Badge>
                      </Show>
                    </span>
                    <Show when={writable()}>
                      <Button
                        size="xs"
                        variant="ghost"
                        onClick={() => removeAssignment(assignment.targetType, assignment.targetId)}
                      >
                        Remove
                      </Button>
                    </Show>
                  </div>
                )}
              </For>
            </Show>
          </div>
        </Panel>
      </div>

      <ConfirmDialog
        open={confirmDelete()}
        onOpenChange={setConfirmDelete}
        title="Delete this patch policy?"
        description="Devices keep the app they have. Queued update history for this policy is removed."
        confirmLabel="Delete policy"
        destructive
        onConfirm={() => void remove()}
      />
    </Page>
  );
}
