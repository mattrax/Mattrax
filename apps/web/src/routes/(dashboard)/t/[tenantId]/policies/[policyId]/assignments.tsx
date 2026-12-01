import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { PolicyRow } from "@mattrax/enterprise-domain/client";
import { Option, Schema } from "effect";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import {
  ErrorText,
  LinkButton,
  Page,
  PageBreadcrumbs,
  PageHeader,
  Panel,
  QueryError,
} from "~/components/mdm/common";
import PolicyViewTabs from "~/components/mdm/policy-view-tabs";
import PagedPicker, {
  PickerSelectionSummary,
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { isPolicyEnabled, policyStatePresentation } from "~/lib/policy-delivery";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";

/** Diff one assignment map against the saved rows, including off-page ids. */
export const assignmentChanges = (
  previousEntries: ReadonlyArray<readonly [string, "include" | "exclude"]>,
  next: ReadonlyMap<string, "include" | "exclude">,
) => {
  const previous = new Map(previousEntries);

  return {
    assign: [...next].flatMap(([id, mode]) => (previous.get(id) === mode ? [] : [{ id, mode }])),
    unassign: [...previous.keys()].filter((id) => !next.has(id)),
  };
};

const precedence = [
  "A direct device exclude removes the policy, including group and user assignments.",
  "A direct device include beats any group include or group exclude.",
  "A group exclude vetoes that policy for the device, including user assignments.",
  "Device-scoped settings are delivered on the device channel to every user of the device.",
  "User-scoped settings are delivered only on the user channel of a linked, verified login.",
  "A device assignment beats a user assignment for the same setting.",
  "A direct user assignment beats that user's directory group assignments.",
  "Between included policies providing the same kind, highest priority wins.",
];

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, policyId } = args.params;

    return preloadPageWithPermissions(args, [
      {
        permission: "policies.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.item(tenantId, "policy", policyId)),
      },
      {
        permission: "policies.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.policyAssignments(tenantId, policyId)),
      },
    ]);
  },
};

export default function PolicyAssignmentsPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("policies.write");
  const policy = useQuery(() => enterpriseQueries.item(params.tenantId, "policy", params.policyId));

  const assignments = useQuery(() =>
    enterpriseQueries.policyAssignments(params.tenantId, params.policyId),
  );

  // Each picker loads one bounded, searchable page when it opens. The page
  // itself only needs the policy and its saved assignments.
  const [devicePickerOpen, setDevicePickerOpen] = createSignal(false);
  const [userPickerOpen, setUserPickerOpen] = createSignal(false);
  const [userGroupPickerOpen, setUserGroupPickerOpen] = createSignal(false);

  const [deviceSearch, setDeviceSearch] = createSignal("");
  const [userSearch, setUserSearch] = createSignal("");
  const [userGroupSearch, setUserGroupSearch] = createSignal("");
  const deviceTerm = createDebouncedSignal(deviceSearch);
  const userTerm = createDebouncedSignal(userSearch);
  const userGroupTerm = createDebouncedSignal(userGroupSearch);

  const devices = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDevices(params.tenantId, {
      q: deviceTerm(),
      view: "options",
      limit: 50,
    }),
    enabled: writable() && devicePickerOpen(),
  }));

  const users = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchUsers(params.tenantId, { q: userTerm(), limit: 50 }),
    enabled: writable() && userPickerOpen(),
  }));

  const userGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDirectoryGroups(params.tenantId, {
      q: userGroupTerm(),
      limit: 50,
    }),
    enabled: writable() && userGroupPickerOpen(),
  }));

  const memberDetail = (count: number) => `${count} member${count === 1 ? "" : "s"}`;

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

  const userOptions = createMemo(() =>
    (users.isSuccess ? users.data.pages : []).flatMap((page) =>
      page.users.map((user) => ({
        id: user.id,
        name: user.name,
        detail: user.email,
        badge: user.source,
      })),
    ),
  );

  const userGroupOptions = createMemo(() =>
    (userGroups.isSuccess ? userGroups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({
        id: group.id,
        name: group.name,
        detail: memberDetail(group.memberCount),
        badge: group.source,
      })),
    ),
  );

  const deviceIndex = createPickerOptionIndex();
  const userIndex = createPickerOptionIndex();
  const userGroupIndex = createPickerOptionIndex();

  createEffect(
    () => deviceOptions(),
    (options) => {
      deviceIndex.remember(options);
    },
  );
  createEffect(
    () => userOptions(),
    (options) => {
      userIndex.remember(options);
    },
  );
  createEffect(
    () => userGroupOptions(),
    (options) => {
      userGroupIndex.remember(options);
    },
  );

  // Assigned rows come from the detail payload so they stay visible (and
  // editable) even when the current page or search no longer includes them.
  createEffect(
    () => assignments.data,
    (data) => {
      if (!data) return;
      deviceIndex.remember(data.devices.map((device) => ({ id: device.id, name: device.name })));
      userIndex.remember(
        data.users.map((user) => ({ id: user.id, name: user.name, detail: user.email })),
      );
      userGroupIndex.remember(
        data.userGroups.map((group) => ({
          id: group.id,
          name: group.name,
          detail: memberDetail(group.memberCount),
        })),
      );
    },
  );

  const [modes, setModes] = createSignal<Map<string, "include" | "exclude">>(new Map());
  const [userModes, setUserModes] = createSignal<Map<string, "include" | "exclude">>(new Map());

  const [userGroupModes, setUserGroupModes] = createSignal<Map<string, "include" | "exclude">>(
    new Map(),
  );

  const devicePickerOptions = createMemo(() =>
    mergePickerOptions(deviceOptions(), new Set(modes().keys()), deviceIndex.known()),
  );
  const userPickerOptions = createMemo(() =>
    mergePickerOptions(userOptions(), new Set(userModes().keys()), userIndex.known()),
  );
  const userGroupPickerOptions = createMemo(() =>
    mergePickerOptions(
      userGroupOptions(),
      new Set(userGroupModes().keys()),
      userGroupIndex.known(),
    ),
  );

  // Readers still need the per-row include/exclude mode, which the pinned
  // picker options do not carry.
  const deviceSummaryOptions = createMemo(() =>
    [...modes()].map(([id, mode]) => ({
      id,
      name: deviceIndex.known().get(id)?.name ?? id,
      badge: mode,
    })),
  );
  const userSummaryOptions = createMemo(() =>
    [...userModes()].map(([id, mode]) => {
      const known = userIndex.known().get(id);

      return { id, name: known?.name ?? id, detail: known?.detail, badge: mode };
    }),
  );
  const userGroupSummaryOptions = createMemo(() =>
    [...userGroupModes()].map(([id, mode]) => {
      const known = userGroupIndex.known().get(id);

      return { id, name: known?.name ?? id, detail: known?.detail, badge: mode };
    }),
  );

  const [message, setMessage] = createSignal<string | null>(null);
  const [dirty, setDirty] = createSignal(false);
  let seededPolicyId: string | undefined;
  createEffect(
    () => ({ policyId: params.policyId, data: assignments.data }),
    ({ policyId, data }) => {
      if (!data) return;

      // Re-seed when the server list changes unless the admin has unsaved
      // edits, so a refetch cannot silently discard or resurrect assignments.
      if (seededPolicyId === policyId && dirty()) return;
      seededPolicyId = policyId;
      setModes(new Map(data.devices.map((device) => [device.id, device.mode])));
      setUserModes(new Map(data.users.map((user) => [user.id, user.mode])));
      setUserGroupModes(new Map(data.userGroups.map((group) => [group.id, group.mode])));
      setDirty(false);
    },
  );

  const save = useMutation(() => ({
    mutationFn: () => {
      const deviceChanges = assignmentChanges(
        (assignments.data?.devices ?? []).map((device) => [device.id, device.mode] as const),
        modes(),
      );

      const userChanges = assignmentChanges(
        (assignments.data?.users ?? []).map((user) => [user.id, user.mode] as const),
        userModes(),
      );

      const userGroupChanges = assignmentChanges(
        (assignments.data?.userGroups ?? []).map((group) => [group.id, group.mode] as const),
        userGroupModes(),
      );

      return enterprise.patchPolicyAssignments(params.tenantId, params.policyId, {
        ...deviceChanges,
        assignUsers: userChanges.assign,
        unassignUsers: userChanges.unassign,
        assignUserGroups: userGroupChanges.assign,
        unassignUserGroups: userGroupChanges.unassign,
      });
    },
    onSuccess: async () => {
      setMessage("Assignments saved.");
      setDirty(false);
      await qc.invalidateQueries({
        queryKey: enterpriseKeys.policyAssignments(params.tenantId, params.policyId),
      });
    },
  }));

  const setMode = (
    setter: (value: Map<string, "include" | "exclude">) => void,
    current: ReadonlyMap<string, "include" | "exclude">,
    id: string,
    mode: "include" | "exclude" | "",
  ) => {
    const next = new Map(current);

    if (mode) next.set(id, mode);
    else next.delete(id);
    setter(next);
    setDirty(true);
  };

  const setDeviceMode = (id: string, mode: "include" | "exclude" | "") =>
    setMode(setModes, modes(), id, mode);

  const setUserMode = (id: string, mode: "include" | "exclude" | "") =>
    setMode(setUserModes, userModes(), id, mode);

  const setUserGroupMode = (id: string, mode: "include" | "exclude" | "") =>
    setMode(setUserGroupModes, userGroupModes(), id, mode);

  const includedCount = () => [...modes().values()].filter((mode) => mode === "include").length;
  const excludedCount = () => [...modes().values()].filter((mode) => mode === "exclude").length;

  const includedUserCount = () =>
    [...userModes().values()].filter((mode) => mode === "include").length;

  const excludedUserCount = () =>
    [...userModes().values()].filter((mode) => mode === "exclude").length;

  const row = () => Option.getOrUndefined(Schema.decodeUnknownOption(PolicyRow)(policy.data));

  const userScopedKinds = () =>
    Object.entries(row()?.configurationScopes ?? {}).flatMap(([kind, scope]) =>
      scope === "user" ? [kind] : [],
    );

  /**
   * A policy with no user-scoped settings keeps the device-channel warning even
   * when it is empty: an empty policy will still be filled with device scope.
   */
  const hasDeviceScopedSettings = () => {
    const configurations = Object.keys(row()?.configurations ?? {});
    const userScoped = new Set(userScopedKinds());

    return userScoped.size === 0 || configurations.some((kind) => !userScoped.has(kind));
  };

  return (
    <Page>
      <PageBreadcrumbs resourceName={row()?.name} />
      <PageHeader
        title={`Assignments — ${row()?.name ?? "Policy"}`}
        description="Direct device assignments beat group assignments. Excludes veto a policy; group excludes can only be overridden by a direct include of that same policy."
        meta={
          <Show when={row()}>
            <Show when={!isPolicyEnabled(row()!)}>
              <Badge variant={policyStatePresentation(row()!).tone} dot="warning">
                Disabled
              </Badge>
            </Show>
            <span class="tabular-nums">
              Priority <span class="text-foreground">{row()?.priority ?? 0}</span>
            </span>
            <span class="text-muted-foreground/40" aria-hidden="true">
              ·
            </span>
            <span class="tabular-nums">{includedCount()} included</span>
            <Show when={excludedCount() > 0}>
              <span class="text-muted-foreground/40" aria-hidden="true">
                ·
              </span>
              <span class="tabular-nums text-destructive">{excludedCount()} excluded</span>
            </Show>
          </Show>
        }
        actions={
          <LinkButton href={`/t/${params.tenantId}/policies/${params.policyId}`} variant="outline">
            Back to {row()?.name ?? "policy"}
          </LinkButton>
        }
      />

      <PolicyViewTabs
        base={`/t/${params.tenantId}/policies/${params.policyId}`}
        active="assignments"
      />

      <QueryError error={policy.error} onRetry={() => void policy.refetch()} />

      <div class="rounded-lg border border-border bg-surface p-4">
        <p class="text-xs font-semibold text-foreground">Precedence</p>
        <ol class="mt-1.5 list-decimal space-y-0.5 pl-5 text-xs leading-relaxed text-muted-foreground">
          <For each={precedence}>{(item) => <li>{item}</li>}</For>
        </ol>
        <p class="mt-2 text-xs text-muted-foreground">
          Ties go to the most recently updated policy, then the smallest id. This policy has
          priority {row()?.priority ?? 0}.
        </p>
      </div>

      <Show
        when={assignments.data}
        fallback={
          <Panel>
            <Show
              when={assignments.isError}
              fallback={
                <div class="space-y-2">
                  <div class="h-4 w-40 animate-pulse rounded bg-muted/60" />
                  <div class="h-24 animate-pulse rounded-lg bg-muted/40" />
                </div>
              }
            >
              <ErrorText error={assignments.error} />
            </Show>
          </Panel>
        }
      >
        {(value) => (
          <div
            class="grid gap-5 lg:grid-cols-(--assignments-grid) lg:items-start"
            style={{ "--assignments-grid": "360px minmax(0,1fr)" }}
          >
            <Panel
              title="Groups"
              description="Assigned from each group's policy list."
              actions={<Badge variant="secondary">{value().groups.length}</Badge>}
            >
              <Show
                when={value().groups.length > 0}
                fallback={
                  <p class="text-xs leading-relaxed text-muted-foreground">
                    This policy is not assigned to a group. Assign it from a group page.
                  </p>
                }
              >
                <div class="space-y-1.5">
                  <For each={value().groups}>
                    {(group) => (
                      <a
                        class="flex items-center justify-between gap-3 rounded-lg border border-border bg-muted/15 px-2.5 py-2 text-xs transition-colors duration-140 ease-swift hover:border-input hover:bg-muted/40 active:bg-muted/60"
                        href={`/t/${params.tenantId}/groups/${group.id}`}
                      >
                        <span class="min-w-0 truncate">{group.name}</span>
                        <Badge
                          variant={group.mode === "exclude" ? "destructive" : "secondary"}
                          class="shrink-0"
                        >
                          {group.mode === "exclude" ? "Group exclude" : "Group include"}
                        </Badge>
                      </a>
                    )}
                  </For>
                </div>
              </Show>
            </Panel>

            <Panel
              title="Direct devices"
              description="Per-device overrides applied before group assignments."
              actions={
                <div class="flex items-center gap-1.5">
                  <Badge variant="secondary">{includedCount()} included</Badge>
                  <Show when={excludedCount() > 0}>
                    <Badge variant="destructive">{excludedCount()} excluded</Badge>
                  </Show>
                </div>
              }
            >
              <div class="space-y-3">
                <Show
                  when={writable()}
                  fallback={
                    <PickerSelectionSummary
                      options={deviceSummaryOptions()}
                      empty="No devices assigned."
                    />
                  }
                >
                  <Show
                    when={devicePickerOpen()}
                    fallback={
                      <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                        <p class="text-xs text-muted-foreground">
                          Load the device list to change direct assignments.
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
                      pinnedInteractive={false}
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
                      viewportHeight={384}
                      rowHeight={34}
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
                        <label class="flex items-center gap-2 px-2.5 text-xs transition-colors duration-140 ease-swift hover:bg-muted/30">
                          <span class="min-w-0 flex-1 truncate">{option.name}</span>
                          <span class="shrink-0 text-xs uppercase tracking-widest text-muted-foreground">
                            {option.badge}
                          </span>
                          <select
                            class="h-7 shrink-0 rounded-lg px-2 text-xs"
                            disabled={!writable()}
                            value={modes().get(option.id) ?? ""}
                            onChange={(event) =>
                              setDeviceMode(
                                option.id,
                                Option.getOrUndefined(
                                  Schema.decodeUnknownOption(
                                    Schema.Literals(["include", "exclude"]),
                                  )(event.currentTarget.value),
                                ) ?? "",
                              )
                            }
                          >
                            <option value="">Not assigned</option>
                            <option value="include">Include</option>
                            <option value="exclude">Exclude</option>
                          </select>
                        </label>
                      )}
                    </PagedPicker>
                  </Show>
                </Show>
                <ErrorText error={save.error} />
                <Show when={message()}>
                  {(text) => (
                    <p
                      role="status"
                      class="animate-in rounded-lg border border-success/25 bg-success/[0.07] px-3 py-2 text-xs text-success-foreground motion-reduce:animate-none fade-in-0 duration-140 ease-swift"
                    >
                      {text()}
                    </p>
                  )}
                </Show>
                <Show
                  when={writable()}
                  fallback={
                    <ReadOnlyNotice>
                      Your role can view assignments but not change them.
                    </ReadOnlyNotice>
                  }
                >
                  <Button disabled={save.isPending} onClick={() => save.mutate()}>
                    {save.isPending ? "Saving…" : "Save assignments"}
                  </Button>
                </Show>
              </div>
            </Panel>

            <Panel
              title="Users"
              description="A user policy follows that user to every linked device. Link users to devices from a device's page."
              actions={
                <div class="flex items-center gap-1.5">
                  <Badge variant="secondary">{includedUserCount()} included</Badge>
                  <Show when={excludedUserCount() > 0}>
                    <Badge variant="destructive">{excludedUserCount()} excluded</Badge>
                  </Show>
                </div>
              }
            >
              <div class="space-y-3">
                <Show when={hasDeviceScopedSettings()}>
                  <p class="rounded-lg border border-warning/30 bg-warning/[0.06] px-3 py-2 text-xs leading-relaxed text-warning-foreground">
                    This policy contains device-scoped settings. Assigning it to a user applies it
                    to every device linked to that user, and every user of those devices receives
                    it. Windows devices converge on their next scheduled check-in; Apple and Android
                    are notified immediately.
                  </p>
                </Show>
                <Show when={userScopedKinds().length > 0}>
                  <p class="rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                    {userScopedKinds().length} user-scoped{" "}
                    {userScopedKinds().length === 1 ? "setting is" : "settings are"} delivered only
                    to a linked, identity-verified Apple user channel (macOS 13+ or Shared iPad).
                    Windows has no per-login channel, so its user scope applies to every user of the
                    device; Android rejects user scope.
                  </p>
                </Show>
                <Show
                  when={writable()}
                  fallback={
                    <PickerSelectionSummary
                      options={userSummaryOptions()}
                      empty="No directory users assigned."
                    />
                  }
                >
                  <Show
                    when={userPickerOpen()}
                    fallback={
                      <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                        <p class="text-xs text-muted-foreground">
                          Load the directory to change user assignments.
                        </p>
                        <Button
                          size="xs"
                          variant="outline"
                          disabled={!writable()}
                          onClick={() => setUserPickerOpen(true)}
                        >
                          Load people
                        </Button>
                      </div>
                    }
                  >
                    <PagedPicker
                      options={userPickerOptions()}
                      pinnedInteractive={false}
                      total={users.data?.pages.at(-1)?.total}
                      search={userSearch()}
                      onSearch={setUserSearch}
                      label="Search directory people"
                      placeholder="Search people by name or email…"
                      loading={users.isPending}
                      fetching={users.isFetching}
                      error={userOptions().length === 0 ? users.error : undefined}
                      onRetry={() => void users.refetch()}
                      hasMore={users.hasNextPage}
                      loadingMore={users.isFetchingNextPage}
                      loadMoreError={users.isFetchNextPageError}
                      onLoadMore={() => {
                        if (users.hasNextPage && !users.isFetchingNextPage)
                          void users.fetchNextPage().catch(() => {});
                      }}
                      viewportHeight={320}
                      rowHeight={40}
                      empty={
                        <p class="px-2.5 py-3 text-xs text-muted-foreground">
                          No directory users match that search.
                        </p>
                      }
                      emptyIdle={
                        <p class="px-2.5 py-3 text-xs text-muted-foreground">
                          No directory users yet. Sync a directory provider to add people.
                        </p>
                      }
                    >
                      {(option) => (
                        <label class="flex items-center gap-3 px-2.5 text-xs transition-colors duration-140 ease-swift hover:bg-muted/30">
                          <span class="min-w-0 flex-1">
                            <span class="block truncate text-foreground">{option.name}</span>
                            <span class="block truncate text-xs text-muted-foreground">
                              {option.detail}
                            </span>
                          </span>
                          <Show when={option.badge}>
                            <Badge variant="outline" class="shrink-0">
                              {option.badge}
                            </Badge>
                          </Show>
                          <select
                            class="h-7 shrink-0 rounded-lg px-2 text-xs"
                            disabled={!writable()}
                            value={userModes().get(option.id) ?? ""}
                            onChange={(event) =>
                              setUserMode(
                                option.id,
                                Option.getOrUndefined(
                                  Schema.decodeUnknownOption(
                                    Schema.Literals(["include", "exclude"]),
                                  )(event.currentTarget.value),
                                ) ?? "",
                              )
                            }
                          >
                            <option value="">Not assigned</option>
                            <option value="include">Include</option>
                            <option value="exclude">Exclude</option>
                          </select>
                        </label>
                      )}
                    </PagedPicker>
                  </Show>
                </Show>
              </div>
            </Panel>

            <Panel
              title="Directory groups"
              description="Policies assigned to an Entra or SCIM group apply to every linked user in it."
              actions={<Badge variant="secondary">{userGroupModes().size}</Badge>}
            >
              <Show
                when={writable()}
                fallback={
                  <PickerSelectionSummary
                    options={userGroupSummaryOptions()}
                    empty="No directory groups assigned."
                  />
                }
              >
                <Show
                  when={userGroupPickerOpen()}
                  fallback={
                    <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                      <p class="text-xs text-muted-foreground">
                        Load the directory to change group assignments.
                      </p>
                      <Button
                        size="xs"
                        variant="outline"
                        disabled={!writable()}
                        onClick={() => setUserGroupPickerOpen(true)}
                      >
                        Load groups
                      </Button>
                    </div>
                  }
                >
                  <PagedPicker
                    options={userGroupPickerOptions()}
                    pinnedInteractive={false}
                    total={userGroups.data?.pages.at(-1)?.total}
                    search={userGroupSearch()}
                    onSearch={setUserGroupSearch}
                    label="Search directory groups"
                    placeholder="Search directory groups…"
                    loading={userGroups.isPending}
                    fetching={userGroups.isFetching}
                    error={userGroupOptions().length === 0 ? userGroups.error : undefined}
                    onRetry={() => void userGroups.refetch()}
                    hasMore={userGroups.hasNextPage}
                    loadingMore={userGroups.isFetchingNextPage}
                    loadMoreError={userGroups.isFetchNextPageError}
                    onLoadMore={() => {
                      if (userGroups.hasNextPage && !userGroups.isFetchingNextPage)
                        void userGroups.fetchNextPage().catch(() => {});
                    }}
                    viewportHeight={320}
                    rowHeight={34}
                    empty={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory groups match that search.
                      </p>
                    }
                    emptyIdle={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory groups synced yet.
                      </p>
                    }
                  >
                    {(option) => (
                      <label class="flex items-center gap-3 px-2.5 text-xs transition-colors duration-140 ease-swift hover:bg-muted/30">
                        <span class="min-w-0 flex-1 truncate">{option.name}</span>
                        <span class="shrink-0 text-xs text-muted-foreground">{option.detail}</span>
                        <select
                          class="h-7 shrink-0 rounded-lg px-2 text-xs"
                          disabled={!writable()}
                          value={userGroupModes().get(option.id) ?? ""}
                          onChange={(event) =>
                            setUserGroupMode(
                              option.id,
                              Option.getOrUndefined(
                                Schema.decodeUnknownOption(Schema.Literals(["include", "exclude"]))(
                                  event.currentTarget.value,
                                ),
                              ) ?? "",
                            )
                          }
                        >
                          <option value="">Not assigned</option>
                          <option value="include">Include</option>
                          <option value="exclude">Exclude</option>
                        </select>
                      </label>
                    )}
                  </PagedPicker>
                </Show>
              </Show>
            </Panel>
          </div>
        )}
      </Show>
    </Page>
  );
}
