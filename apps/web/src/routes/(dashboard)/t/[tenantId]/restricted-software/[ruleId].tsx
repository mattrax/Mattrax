import { DeviceId, GroupId } from "@mattrax/crypto";
import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import { Page, PageHeader, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import PagedPicker, {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { Input, Label, NativeSelect, Textarea } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { toast, toastFailure } from "~/components/toast";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type {
  RestrictedSoftwareAssignmentInfo,
  RestrictedSoftwareDetail,
} from "@mattrax/enterprise-domain/client";
import {
  CreateRestrictedSoftwareRequest,
  PatchRestrictedSoftwareRequest,
  RESTRICTED_SOFTWARE_ACTION_LABELS,
  RESTRICTED_SOFTWARE_ACTIONS,
  RESTRICTED_SOFTWARE_MATCH_LABELS,
  RESTRICTED_SOFTWARE_MATCH_TYPES_BY_PLATFORM,
  RESTRICTED_SOFTWARE_PLATFORM_LABELS,
  RESTRICTED_SOFTWARE_PLATFORMS,
  RESTRICTED_SOFTWARE_LIMITS,
  restrictedSoftwareCapability,
  restrictedSoftwareProblem,
} from "@mattrax/enterprise-domain/client";
import { useNavigate } from "~/lib/navigation";
import { AccessDenied, useCan } from "~/lib/permissions";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { restrictedSoftwareQueryAccess } from "./query-access";

type Draft = {
  name: string;
  platform: string;
  matchType: string;
  matchValue: string;
  action: string;
  message: string;
  notificationEmails: string;
  enabled: boolean;
};

const emptyDraft = (): Draft => ({
  name: "",
  platform: "apple",
  matchType: "bundle-id",
  matchValue: "",
  action: "kill-process",
  message: "",
  notificationEmails: "",
  enabled: true,
});

const draftFrom = (detail: RestrictedSoftwareDetail): Draft => ({
  name: detail.rule.name,
  platform: detail.rule.platform,
  matchType: detail.rule.matchType,
  matchValue: detail.rule.matchValue,
  action: detail.rule.action,
  message: detail.rule.message ?? "",
  notificationEmails: detail.rule.notificationEmails.join(", "),
  enabled: detail.rule.enabled,
});

/**
 * The editor creates queries and effects as soon as it mounts. A reader without
 * `restricted_software.read` must be refused before any of that runs, otherwise
 * a disabled (pending) query read replaces the access-denied page with a
 * loading state.
 */
/** Read query data only after success so a pending query cannot suspend the page. */
function settledQueryData<T>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined {
  return query.isSuccess ? query.data : undefined;
}

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, ruleId } = args.params;

    if (!tenantId || !ruleId) return;

    return preloadPageWithPermissions(
      args,
      ruleId === "new"
        ? []
        : [
            {
              permission: "restricted_software.read" as const,
              load: () =>
                queryClient.ensureQueryData(
                  enterpriseQueries.restrictedSoftwareRule(tenantId, ruleId),
                ),
            },
          ],
    );
  },
};

export default function RestrictedSoftwareEditorPage() {
  const { can } = useCan();

  return (
    <Show when={can("restricted_software.read")} fallback={<AccessDenied />}>
      <RestrictedSoftwareEditor />
    </Show>
  );
}

function RestrictedSoftwareEditor() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("restricted_software.write");
  const isNew = () => params.ruleId === "new";

  const queryAccess = () =>
    restrictedSoftwareQueryAccess({
      read: can("restricted_software.read"),
      write: writable(),
      isNew: isNew(),
      violationsView: false,
    });
  const detail = useQuery(() => {
    const options = enterpriseQueries.restrictedSoftwareRule(
      params.tenantId,
      isNew() ? "" : params.ruleId,
    );

    return {
      ...options,
      enabled: options.enabled && queryAccess().detail && Boolean(params.ruleId),
    };
  });
  const [targetPickerOpen, setTargetPickerOpen] = createSignal(false);
  const [targetType, setTargetType] = createSignal<"device" | "group">("device");
  const [targetSearch, setTargetSearch] = createSignal("");
  const targetTerm = createDebouncedSignal(targetSearch);

  const targetDevices = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDevices(params.tenantId, {
      q: targetTerm(),
      view: "options",
      limit: 50,
    }),
    enabled: queryAccess().targets && targetPickerOpen() && targetType() === "device",
  }));
  const targetGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, { q: targetTerm(), limit: 50 }),
    enabled: queryAccess().targets && targetPickerOpen() && targetType() === "group",
  }));

  const targetDeviceOptions = createMemo(() =>
    (targetDevices.isSuccess ? targetDevices.data.pages : []).flatMap((page) =>
      page.devices.map((device) => ({
        id: device.id,
        name: device.name,
        detail: device.serial ?? undefined,
        badge: device.proto,
      })),
    ),
  );
  const targetGroupOptions = createMemo(() =>
    (targetGroups.isSuccess ? targetGroups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({ id: group.id, name: group.name, badge: group.kind })),
    ),
  );
  const targetIndex = createPickerOptionIndex();
  createEffect(
    () => [...targetDeviceOptions(), ...targetGroupOptions()],
    (options) => {
      targetIndex.remember(options);
    },
  );

  const [draft, setDraft] = createSignal<Draft>(emptyDraft());
  const [assignments, setAssignments] = createSignal<RestrictedSoftwareAssignmentInfo[]>([]);
  const [savedAssignments, setSavedAssignments] = createSignal<RestrictedSoftwareAssignmentInfo[]>(
    [],
  );
  const [targetId, setTargetId] = createSignal("");
  const [targetMode, setTargetMode] = createSignal<"include" | "exclude">("include");
  const [confirmDelete, setConfirmDelete] = createSignal(false);

  createEffect(
    () => settledQueryData(detail),
    (data) => {
      if (!data) return;

      setDraft(draftFrom(data));
      setAssignments([...data.assignments]);
      setSavedAssignments([...data.assignments]);
    },
  );

  const capability = createMemo(() =>
    restrictedSoftwareCapability(
      draft().platform as (typeof RESTRICTED_SOFTWARE_PLATFORMS)[number],
      draft().action as (typeof RESTRICTED_SOFTWARE_ACTIONS)[number],
    ),
  );

  const matchTypes = createMemo(
    () =>
      RESTRICTED_SOFTWARE_MATCH_TYPES_BY_PLATFORM[
        draft().platform as (typeof RESTRICTED_SOFTWARE_PLATFORMS)[number]
      ] ?? [],
  );

  const targetPickerOptions = createMemo(() =>
    mergePickerOptions(
      targetType() === "device" ? targetDeviceOptions() : targetGroupOptions(),
      new Set(targetId() ? [targetId()] : []),
      targetIndex.known(),
    ),
  );

  const targetTotal = () =>
    targetType() === "device"
      ? targetDevices.data?.pages.at(-1)?.total
      : targetGroups.data?.pages.at(-1)?.total;

  const targetLoading = () =>
    targetType() === "device" ? targetDevices.isPending : targetGroups.isPending;

  const targetFetching = () =>
    targetType() === "device" ? targetDevices.isFetching : targetGroups.isFetching;

  const targetError = () => (targetType() === "device" ? targetDevices.error : targetGroups.error);

  const targetHasMore = () =>
    targetType() === "device" ? targetDevices.hasNextPage : targetGroups.hasNextPage;

  const targetLoadingMore = () =>
    targetType() === "device" ? targetDevices.isFetchingNextPage : targetGroups.isFetchingNextPage;

  const targetLoadMoreError = () =>
    targetType() === "device"
      ? targetDevices.isFetchNextPageError
      : targetGroups.isFetchNextPageError;

  const loadMoreTargets = () => {
    if (targetType() === "device") {
      if (targetDevices.hasNextPage && !targetDevices.isFetchingNextPage)
        void targetDevices.fetchNextPage().catch(() => {});
      return;
    }

    if (targetGroups.hasNextPage && !targetGroups.isFetchingNextPage)
      void targetGroups.fetchNextPage().catch(() => {});
  };

  const validation = createMemo(() =>
    restrictedSoftwareProblem({
      name: draft().name,
      platform: draft().platform,
      matchType: draft().matchType,
      matchValue: draft().matchValue,
      action: draft().action,
      message: draft().message,
      notificationEmails: draft()
        .notificationEmails.split(/[\s,;]+/)
        .map((email) => email.trim())
        .filter(Boolean),
    }),
  );

  const update = (field: keyof Draft, value: string | boolean) =>
    setDraft((current) => ({ ...current, [field]: value }));

  const changePlatform = (platform: string) => {
    const allowed =
      RESTRICTED_SOFTWARE_MATCH_TYPES_BY_PLATFORM[
        platform as (typeof RESTRICTED_SOFTWARE_PLATFORMS)[number]
      ];

    setDraft((current) => ({
      ...current,
      platform,
      matchType: allowed?.includes(current.matchType as never)
        ? current.matchType
        : (allowed?.[0] ?? "bundle-id"),
    }));
  };

  const payload = () => ({
    name: draft().name.trim(),
    platform: draft().platform as CreateRestrictedSoftwareRequest["platform"],
    matchType: draft().matchType as CreateRestrictedSoftwareRequest["matchType"],
    matchValue: draft().matchValue.trim(),
    action: draft().action as CreateRestrictedSoftwareRequest["action"],
    message: draft().message.trim() || null,
    notificationEmails: draft()
      .notificationEmails.split(/[\s,;]+/)
      .map((email) => email.trim())
      .filter(Boolean),
    enabled: draft().enabled,
  });

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async () => {
      const body = payload();

      if (isNew()) {
        const created = await enterprise.createRestrictedSoftware(params.tenantId, body);
        return created.id;
      }

      const current = settledQueryData(detail);

      if (!current) throw new Error("The rule could not be loaded.");

      await enterprise.patchRestrictedSoftware(params.tenantId, current.rule.id, {
        ...body,
        expectedUpdatedAt: current.rule.updatedAt,
      } satisfies PatchRestrictedSoftwareRequest);

      return current.rule.id;
    },
    onSuccess: (id) => {
      navigate(`/t/${params.tenantId}/restricted-software/${id}`);
      void qc.invalidateQueries({ queryKey: enterpriseKeys.restrictedSoftware(params.tenantId) });
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.restrictedSoftwareRule(params.tenantId, id),
      });
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.restrictedSoftwareViolations(params.tenantId),
      });
      toast.success(isNew() ? "Rule created" : "Rule saved", {
        description: "Scope is applied on each device's next check-in.",
      });
    },
    onError: (error) => {
      toastFailure("Could not save the rule", error, "Try again in a moment.");
    },
  }));

  const saveAssignments = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async () => {
      if (isNew()) return;

      const previous = savedAssignments();
      const next = assignments();
      const key = (assignment: { targetType: string; targetId: string }) =>
        `${assignment.targetType}:${assignment.targetId}`;

      await enterprise.patchRestrictedSoftwareAssignments(params.tenantId, params.ruleId, {
        assign: next.map((assignment) => ({
          targetType: assignment.targetType,
          targetId: assignment.targetId,
          mode: assignment.mode,
        })),
        unassign: previous
          .filter((assignment) => !next.some((row) => key(row) === key(assignment)))
          .map((assignment) => ({
            targetType: assignment.targetType,
            targetId: assignment.targetId,
          })),
      });
    },
    onSuccess: () => {
      setSavedAssignments([...assignments()]);
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.restrictedSoftwareRule(params.tenantId, params.ruleId),
      });
      void qc.invalidateQueries({ queryKey: enterpriseKeys.restrictedSoftware(params.tenantId) });
      toast.success("Scope saved");
    },
    onError: (error) => {
      toastFailure("Could not save scope", error, "Try again in a moment.");
    },
  }));

  const remove = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteRestrictedSoftware(params.tenantId, params.ruleId),
    onSuccess: () => {
      navigate(`/t/${params.tenantId}/restricted-software`);
      void qc.invalidateQueries({ queryKey: enterpriseKeys.restrictedSoftware(params.tenantId) });
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.restrictedSoftwareViolations(params.tenantId),
      });
      toast.success("Rule deleted");
    },
  }));

  const addTarget = () => {
    const id = targetId();

    if (!id) return;

    const targetIdValue =
      targetType() === "device" ? DeviceId.fromParam(id) : GroupId.fromParam(id);

    setAssignments((current) => {
      if (current.some((row) => row.targetType === targetType() && row.targetId === targetIdValue))
        return current.map((row) =>
          row.targetType === targetType() && row.targetId === targetIdValue
            ? { ...row, mode: targetMode() }
            : row,
        );

      const option = targetPickerOptions().find((row) => row.id === id);

      return [
        ...current,
        {
          targetType: targetType(),
          targetId: targetIdValue,
          mode: targetMode(),
          name: option?.name ?? id,
        },
      ];
    });
    setTargetId("");
  };

  return (
    <Show when={can("restricted_software.read")} fallback={<AccessDenied />}>
      <Page>
        <PageHeader
          title={isNew() ? "New rule" : draft().name || "Restricted software rule"}
          description="Detect an application in the inventory and act on it where the platform supports enforcement."
          meta={
            <Show when={!isNew() && settledQueryData(detail)}>
              <TimeHoverCard
                label="Updated"
                value={settledQueryData(detail)!.rule.updatedAt}
                display="local"
                class="w-auto"
              />
            </Show>
          }
          actions={
            <Show when={!isNew() && writable()}>
              <Button
                variant="outline"
                size="sm"
                disabled={remove.isPending}
                onClick={() => setConfirmDelete(true)}
              >
                Delete rule
              </Button>
            </Show>
          }
        />

        <Show
          when={!detail.isError}
          fallback={<QueryError error={detail.error} onRetry={() => void detail.refetch()} />}
        >
          <Panel
            title="Rule"
            description="The identifier is matched against the installed-application inventory on every report."
          >
            <div class="grid gap-4 sm:grid-cols-2">
              <div class="sm:col-span-2">
                <Label for="rs-name">Name</Label>
                <Input
                  id="rs-name"
                  value={draft().name}
                  disabled={!writable()}
                  onInput={(event) => update("name", event.currentTarget.value)}
                  placeholder="Block example suite"
                />
              </div>

              <div>
                <Label for="rs-platform">Platform</Label>
                <NativeSelect
                  id="rs-platform"
                  value={draft().platform}
                  disabled={!writable()}
                  onChange={(event) => changePlatform(event.currentTarget.value)}
                >
                  <For each={RESTRICTED_SOFTWARE_PLATFORMS}>
                    {(platform) => (
                      <option value={platform}>
                        {RESTRICTED_SOFTWARE_PLATFORM_LABELS[platform]}
                      </option>
                    )}
                  </For>
                </NativeSelect>
              </div>

              <div>
                <Label for="rs-match-type">Identifier</Label>
                <NativeSelect
                  id="rs-match-type"
                  value={draft().matchType}
                  disabled={!writable()}
                  onChange={(event) => update("matchType", event.currentTarget.value)}
                >
                  <For each={matchTypes()}>
                    {(matchType) => (
                      <option value={matchType}>
                        {RESTRICTED_SOFTWARE_MATCH_LABELS[matchType]}
                      </option>
                    )}
                  </For>
                </NativeSelect>
              </div>

              <div class="font-mono sm:col-span-2">
                <Label for="rs-match-value">
                  {RESTRICTED_SOFTWARE_MATCH_LABELS[
                    draft().matchType as keyof typeof RESTRICTED_SOFTWARE_MATCH_LABELS
                  ] ?? "Value"}
                </Label>
                <Input
                  id="rs-match-value"
                  value={draft().matchValue}
                  disabled={!writable()}
                  onInput={(event) => update("matchValue", event.currentTarget.value)}
                  placeholder={
                    draft().platform === "android"
                      ? "com.example.app"
                      : draft().platform === "win"
                        ? "{12345678-1234-1234-1234-123456789ABC}"
                        : "com.example.App"
                  }
                />
              </div>

              <div>
                <Label for="rs-action">Action</Label>
                <NativeSelect
                  id="rs-action"
                  value={draft().action}
                  disabled={!writable()}
                  onChange={(event) => update("action", event.currentTarget.value)}
                >
                  <For each={RESTRICTED_SOFTWARE_ACTIONS}>
                    {(action) => (
                      <option value={action}>{RESTRICTED_SOFTWARE_ACTION_LABELS[action]}</option>
                    )}
                  </For>
                </NativeSelect>
              </div>

              <div class="flex items-end">
                <label class="flex items-center gap-2 text-xs text-foreground">
                  <Input
                    type="checkbox"
                    class="size-3.5 shrink-0"
                    checked={draft().enabled}
                    disabled={!writable()}
                    onChange={(event) => update("enabled", event.currentTarget.checked)}
                  />
                  Rule enabled
                </label>
              </div>

              <div class="sm:col-span-2">
                <Label for="rs-message">Operator note (optional)</Label>
                <Textarea
                  id="rs-message"
                  rows={3}
                  value={draft().message}
                  disabled={!writable()}
                  onInput={(event) => update("message", event.currentTarget.value)}
                  placeholder="Why this rule exists. The macOS agent does not display it on the device."
                />
              </div>

              <div class="sm:col-span-2">
                <Label for="rs-email">Email recipients (optional)</Label>
                <Input
                  id="rs-email"
                  value={draft().notificationEmails}
                  disabled={!writable()}
                  onInput={(event) => update("notificationEmails", event.currentTarget.value)}
                  placeholder="security@example.com, it@example.com"
                />
                <p class="mt-1 text-xs text-muted-foreground">
                  Up to {RESTRICTED_SOFTWARE_LIMITS.maxNotificationEmails} addresses. The
                  <code class="font-mono"> restricted_software.violation </code>
                  webhook is sent regardless.
                </p>
              </div>
            </div>

            <div class="mt-4 rounded-md border border-border bg-surface p-3">
              <div class="flex flex-wrap items-center gap-2">
                <Badge
                  variant={
                    capability().mode === "detection-only"
                      ? "warning"
                      : capability().mode === "policy"
                        ? "success"
                        : "brand"
                  }
                >
                  {capability().label}
                </Badge>
                <span class="text-xs text-muted-foreground">
                  {
                    RESTRICTED_SOFTWARE_PLATFORM_LABELS[
                      draft().platform as keyof typeof RESTRICTED_SOFTWARE_PLATFORM_LABELS
                    ]
                  }{" "}
                  ·{" "}
                  {
                    RESTRICTED_SOFTWARE_ACTION_LABELS[
                      draft().action as keyof typeof RESTRICTED_SOFTWARE_ACTION_LABELS
                    ]
                  }
                </span>
              </div>
              <p class="mt-2 text-xs leading-relaxed text-muted-foreground">
                {capability().detail}
              </p>
              <Show when={draft().platform === "apple"}>
                <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                  Apple rules also match inventory on iPhone and iPad. Those devices have no
                  mattraxd agent, so the match is recorded as detection-only there.
                </p>
              </Show>
            </div>

            <Show when={validation()}>
              {(problem) => <p class="mt-3 text-xs text-destructive">{problem()}</p>}
            </Show>

            <Show when={writable()}>
              <div class="mt-4 flex justify-end">
                <Button
                  disabled={Boolean(validation()) || save.isPending || detail.isLoading}
                  onClick={() => save.mutate()}
                >
                  {isNew() ? "Create rule" : "Save changes"}
                </Button>
              </div>
            </Show>
          </Panel>

          <Show when={!isNew()}>
            <Panel
              title="Scope"
              description="Assign devices or groups. An exclude vetoes a group include; a direct device include wins."
              actions={
                <Show when={writable()}>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={saveAssignments.isPending}
                    onClick={() => saveAssignments.mutate()}
                  >
                    Save scope
                  </Button>
                </Show>
              }
            >
              <Show
                when={assignments().length > 0}
                fallback={
                  <p class="text-xs text-muted-foreground">
                    Not scoped yet. Add at least one device or group for the rule to apply.
                  </p>
                }
              >
                <ul class="divide-y divide-border">
                  <For each={assignments()}>
                    {(assignment) => (
                      <li class="flex flex-wrap items-center justify-between gap-2 py-2 text-xs">
                        <span class="flex min-w-0 items-center gap-2">
                          <Badge variant="outline">
                            {assignment.targetType === "device" ? "Device" : "Group"}
                          </Badge>
                          <span class="truncate text-foreground">{assignment.name}</span>
                        </span>
                        <span class="flex items-center gap-2">
                          <span class="text-xs uppercase tracking-wide text-muted-foreground">
                            {assignment.mode}
                          </span>
                          <Show when={writable()}>
                            <Button
                              variant="ghost"
                              size="sm"
                              onClick={() =>
                                setAssignments((current) =>
                                  current.filter(
                                    (row) =>
                                      !(
                                        row.targetType === assignment.targetType &&
                                        row.targetId === assignment.targetId
                                      ),
                                  ),
                                )
                              }
                            >
                              Remove
                            </Button>
                          </Show>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>

              <Show when={writable()}>
                <Show
                  when={targetPickerOpen()}
                  fallback={
                    <div class="mt-4 flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                      <p class="text-xs text-muted-foreground">
                        Load the device and group lists to add scope targets.
                      </p>
                      <Button size="xs" variant="outline" onClick={() => setTargetPickerOpen(true)}>
                        Load targets
                      </Button>
                    </div>
                  }
                >
                  <div class="mt-4 space-y-2">
                    <div class="flex flex-col gap-2 sm:flex-row sm:items-center">
                      <div class="sm:w-32">
                        <NativeSelect
                          value={targetType()}
                          onChange={(event) => {
                            setTargetType(event.currentTarget.value as "device" | "group");
                            setTargetId("");
                            setTargetSearch("");
                          }}
                        >
                          <option value="device">Device</option>
                          <option value="group">Group</option>
                        </NativeSelect>
                      </div>
                      <div class="sm:w-30">
                        <NativeSelect
                          value={targetMode()}
                          onChange={(event) =>
                            setTargetMode(event.currentTarget.value as "include" | "exclude")
                          }
                        >
                          <option value="include">Include</option>
                          <option value="exclude">Exclude</option>
                        </NativeSelect>
                      </div>
                      <Button variant="outline" onClick={addTarget} disabled={!targetId()}>
                        Add
                      </Button>
                    </div>
                    <PagedPicker
                      options={targetPickerOptions()}
                      total={targetTotal()}
                      search={targetSearch()}
                      onSearch={setTargetSearch}
                      label={`Search ${targetType()}s`}
                      placeholder={`Search ${targetType()}s…`}
                      loading={targetLoading()}
                      fetching={targetFetching()}
                      error={targetPickerOptions().length === 0 ? targetError() : undefined}
                      onRetry={() =>
                        void (targetType() === "device"
                          ? targetDevices.refetch()
                          : targetGroups.refetch())
                      }
                      hasMore={targetHasMore()}
                      loadingMore={targetLoadingMore()}
                      loadMoreError={targetLoadMoreError()}
                      onLoadMore={loadMoreTargets}
                      viewportHeight={224}
                      rowHeight={32}
                      empty={
                        <p class="px-2.5 py-3 text-xs text-muted-foreground">
                          No {targetType()}s match that search.
                        </p>
                      }
                      emptyIdle={
                        <p class="px-2.5 py-3 text-xs text-muted-foreground">
                          No {targetType()}s available.
                        </p>
                      }
                    >
                      {(option) => (
                        <label class="flex cursor-pointer items-center gap-2 px-2.5 text-xs transition-colors duration-140 ease-swift hover:bg-muted/30">
                          <Input
                            type="radio"
                            name="restricted-software-target"
                            class="size-3.5"
                            checked={targetId() === option.id}
                            onChange={() => setTargetId(option.id)}
                          />
                          <span class="min-w-0 flex-1 truncate">{option.name}</span>
                          <span class="shrink-0 text-xs uppercase tracking-wide text-muted-foreground">
                            {option.badge}
                          </span>
                        </label>
                      )}
                    </PagedPicker>
                  </div>
                </Show>
              </Show>
            </Panel>

            <Show when={(settledQueryData(detail)?.rule.openViolationCount ?? 0) > 0}>
              <Panel
                title="Violations"
                description="Open violations are listed on the fleet view and the device timeline."
              >
                <p class="text-xs text-muted-foreground">
                  {settledQueryData(detail)?.rule.openViolationCount} open violation
                  {settledQueryData(detail)?.rule.openViolationCount === 1 ? "" : "s"}.
                </p>
                <a
                  href={`/t/${params.tenantId}/restricted-software?rule=${params.ruleId}`}
                  class="mt-2 inline-block text-xs text-brand-foreground hover:underline"
                >
                  Open the violations view
                </a>
              </Panel>
            </Show>
          </Show>
        </Show>

        <ConfirmDialog
          open={confirmDelete()}
          onOpenChange={setConfirmDelete}
          title="Delete this rule?"
          description="The rule, its scope and its violation history are removed. Installed software is not changed."
          confirmLabel="Delete rule"
          destructive
          pending={remove.isPending}
          error={remove.error}
          requireText={settledQueryData(detail)?.rule.name ?? draft().name}
          onConfirm={() => remove.mutate()}
        />
      </Page>
    </Show>
  );
}
