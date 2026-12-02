import { useParams } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { Option, Schema } from "effect";
import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { ErrorText, Field, Page, PageHeader, Panel } from "~/components/mdm/common";
import PagedPicker, {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import GroupRuleBuilder from "~/components/mdm/group-rules";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { Input } from "@mattrax/ui";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type { DynamicGroupKind, DynamicGroupRules } from "@mattrax/enterprise-domain/client";
import { AccessDenied, useCan } from "~/lib/permissions";

export default function NewGroupPage() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const [name, setName] = createSignal("");
  const [notes, setNotes] = createSignal("");
  const [kind, setKind] = createSignal<DynamicGroupKind>("manual");
  const [directoryMode, setDirectoryMode] = createSignal(false);
  const [directoryAutoSelect, setDirectoryAutoSelect] = createSignal(false);
  const [directoryGroupId, setDirectoryGroupId] = createSignal<string | null>(null);
  const [rules, setRules] = createSignal<DynamicGroupRules>({ version: 1 });
  const [devices, setDevices] = createSignal<Set<string>>(new Set());
  const [policies, setPolicies] = createSignal<Set<string>>(new Set());

  // Every collection loads one bounded, searchable page when the control that
  // needs it opens, not when the page mounts.
  const [devicePickerOpen, setDevicePickerOpen] = createSignal(false);
  const [policyPickerOpen, setPolicyPickerOpen] = createSignal(false);
  const [directoryPickerOpen, setDirectoryPickerOpen] = createSignal(false);

  const [deviceSearch, setDeviceSearch] = createSignal("");
  const [policySearch, setPolicySearch] = createSignal("");
  const [directorySearch, setDirectorySearch] = createSignal("");
  const deviceTerm = createDebouncedSignal(deviceSearch);
  const policyTerm = createDebouncedSignal(policySearch);
  const directoryTerm = createDebouncedSignal(directorySearch);

  const deviceList = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDevices(params.tenantId, {
      q: deviceTerm(),
      view: "options",
      limit: 50,
    }),
    enabled: devicePickerOpen(),
  }));

  const policyList = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchPolicies(params.tenantId, { q: policyTerm(), limit: 50 }),
    enabled: policyPickerOpen(),
  }));

  const directoryGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDirectoryGroups(params.tenantId, {
      q: directoryTerm(),
      limit: 50,
    }),
    enabled: directoryMode() && directoryPickerOpen(),
  }));

  // Offered by the group criterion picker. A native select cannot page, so it
  // gets one bounded page; a new group has no id to exclude.
  const groupList = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, { limit: 200 }),
    enabled: kind() === "dynamic",
  }));

  const deviceOptions = createMemo(() =>
    (deviceList.isSuccess ? deviceList.data.pages : []).flatMap((page) =>
      page.devices.map((device) => ({
        id: device.id,
        name: device.name,
        detail: device.serial ?? undefined,
        badge: device.proto,
      })),
    ),
  );
  const policyOptions = createMemo(() =>
    (policyList.isSuccess ? policyList.data.pages : []).flatMap((page) =>
      page.policies.map((policy) => ({
        id: policy.id,
        name: policy.name,
        detail: `priority ${policy.priority}`,
      })),
    ),
  );
  const directoryOptions = createMemo(() =>
    (directoryGroups.isSuccess ? directoryGroups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({
        id: group.id,
        name: group.name,
        detail: `${group.memberCount} member${group.memberCount === 1 ? "" : "s"}`,
        badge: group.source,
      })),
    ),
  );

  const deviceIndex = createPickerOptionIndex();
  const policyIndex = createPickerOptionIndex();
  const directoryIndex = createPickerOptionIndex();
  createEffect(
    () => deviceOptions(),
    (options) => {
      deviceIndex.remember(options);
    },
  );
  createEffect(
    () => policyOptions(),
    (options) => {
      policyIndex.remember(options);
    },
  );
  createEffect(
    () => directoryOptions(),
    (options) => {
      directoryIndex.remember(options);
    },
  );

  const devicePickerOptions = createMemo(() =>
    mergePickerOptions(deviceOptions(), devices(), deviceIndex.known()),
  );
  const policyPickerOptions = createMemo(() =>
    mergePickerOptions(policyOptions(), policies(), policyIndex.known()),
  );
  const directoryPickerOptions = createMemo(() =>
    mergePickerOptions(
      directoryOptions(),
      new Set(directoryGroupId() ? [directoryGroupId()!] : []),
      directoryIndex.known(),
    ),
  );

  const membershipMode = () => (directoryMode() ? "directory" : kind());

  // The directory query only starts once directory mode is selected. Pick its
  // first group when the page arrives, unless the operator already chose one.
  createEffect(
    () => ({
      auto: directoryAutoSelect(),
      groups: directoryGroups.isSuccess ? directoryGroups.data.pages[0]?.groups : undefined,
    }),
    ({ auto, groups }) => {
      const first = groups?.[0];

      if (!auto || !first) return;

      setDirectoryGroupId((current) => current ?? first.id);
      setDirectoryAutoSelect(false);
    },
  );

  const create = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.createGroup(params.tenantId, {
        name: name(),
        notes: notes() || null,
        kind: kind(),
        rules: kind() === "dynamic" ? rules() : null,
        directoryGroupId: directoryGroupId(),
        devices: membershipMode() === "manual" ? [...devices()] : [],
        policies: [...policies()],
      }),
    onSuccess: async ({ id }) => {
      await qc.invalidateQueries({ queryKey: enterpriseKeys.list(params.tenantId, "group") });
      await qc.invalidateQueries({
        queryKey: enterpriseKeys.entitySearchPrefix(params.tenantId, "group"),
      });
      await qc.invalidateQueries({
        queryKey: enterpriseKeys.deviceGroupScopeDirectory(params.tenantId),
      });
      navigate(`/t/${params.tenantId}/groups/${id}`);
    },
  }));

  const toggle = (set: () => Set<string>, update: (v: Set<string>) => void, id: string) => {
    const next = new Set(set());

    if (next.has(id)) next.delete(id);
    else next.add(id);
    update(next);
  };

  const devicesDescription = () => {
    if (membershipMode() === "dynamic") return "Membership is computed from the rules.";

    if (membershipMode() === "directory") return "Membership is derived from the directory group.";

    return "Pick devices to include now.";
  };

  return (
    <Show when={can("groups.write")} fallback={<AccessDenied />}>
      <Page>
        <PageHeader
          title="Create group"
          description="Create a reusable deployment target and optionally scope it now."
        />
        <form
          class="flex flex-col items-start gap-5 lg:flex-row"
          onSubmit={(event) => {
            event.preventDefault();
            create.mutate();
          }}
        >
          <Panel
            title="Group details"
            description="Name the target, then choose how devices become members."
            class="min-w-0 flex-1"
          >
            <div class="space-y-4">
              <Field label="Name">
                <Input required value={name()} onInput={(e) => setName(e.currentTarget.value)} />
              </Field>
              <Field label="Notes" hint="Optional context for other administrators.">
                <textarea
                  class="min-h-28 rounded-lg border border-input bg-transparent px-3 py-2 text-sm outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/30"
                  value={notes()}
                  onInput={(e) => setNotes(e.currentTarget.value)}
                  placeholder="What is this group for?"
                />
              </Field>
              <Field label="Membership">
                <select
                  class="h-8 rounded-lg px-2.5 pr-8 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/30"
                  value={membershipMode()}
                  onChange={(e) => {
                    const value = Option.getOrUndefined(
                      Schema.decodeUnknownOption(
                        Schema.Literals(["manual", "dynamic", "directory"]),
                      )(e.currentTarget.value),
                    );

                    if (value === "dynamic") {
                      setDirectoryMode(false);
                      setDirectoryAutoSelect(false);
                      setDirectoryGroupId(null);
                      setDevices(new Set<string>());
                      setKind("dynamic");
                    } else if (value === "directory") {
                      setKind("manual");
                      setDirectoryMode(true);
                      setDirectoryAutoSelect(true);
                      setDirectoryPickerOpen(true);
                      setDevices(new Set<string>());
                      setDirectoryGroupId(null);
                    } else if (value === "manual") {
                      setDirectoryMode(false);
                      setDirectoryAutoSelect(false);
                      setDirectoryGroupId(null);
                      setKind("manual");
                    }
                  }}
                >
                  <option value="manual">Manual — choose devices</option>
                  <option value="dynamic">Dynamic — match device rules</option>
                  <option value="directory">Linked directory group — follow IdP membership</option>
                </select>
              </Field>
              <Show when={membershipMode() === "directory"}>
                <Field
                  label="Directory group"
                  hint="Devices are derived from each member's linked devices."
                >
                  <PagedPicker
                    options={directoryPickerOptions()}
                    total={directoryGroups.data?.pages.at(-1)?.total}
                    search={directorySearch()}
                    onSearch={setDirectorySearch}
                    label="Search directory groups"
                    placeholder="Search directory groups…"
                    loading={directoryGroups.isPending}
                    fetching={directoryGroups.isFetching}
                    error={directoryOptions().length === 0 ? directoryGroups.error : undefined}
                    onRetry={() => void directoryGroups.refetch()}
                    hasMore={directoryGroups.hasNextPage}
                    loadingMore={directoryGroups.isFetchingNextPage}
                    loadMoreError={directoryGroups.isFetchNextPageError}
                    onLoadMore={() => {
                      if (directoryGroups.hasNextPage && !directoryGroups.isFetchingNextPage)
                        void directoryGroups.fetchNextPage().catch(() => {});
                    }}
                    viewportHeight={192}
                    rowHeight={32}
                    empty={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory groups match that search.
                      </p>
                    }
                    emptyIdle={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory groups are synced yet. Connect Entra ID or SCIM in Settings
                        first.
                      </p>
                    }
                  >
                    {(option) => (
                      <label class="flex cursor-pointer items-center gap-2 px-2.5 text-xs transition-colors duration-140 ease-swift hover:bg-muted/30">
                        <Input
                          type="radio"
                          name="directory-group"
                          class="size-3.5"
                          checked={directoryGroupId() === option.id}
                          onChange={() => setDirectoryGroupId(option.id)}
                        />
                        <span class="min-w-0 flex-1 truncate">{option.name}</span>
                        <span class="shrink-0 text-xs text-muted-foreground">{option.detail}</span>
                      </label>
                    )}
                  </PagedPicker>
                </Field>
                <p class="rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                  Membership is recomputed whenever the directory group's members or a member's
                  linked devices change. Add devices by linking them to directory users on the
                  device page; the group's device list is read-only.
                </p>
              </Show>
              <Show when={kind() === "dynamic"}>
                <div class="animate-in rounded-lg border border-border bg-surface p-3 motion-reduce:animate-none fade-in-0 slide-in-from-top-1 duration-150 ease-swift">
                  <GroupRuleBuilder
                    rules={rules()}
                    onChange={setRules}
                    groups={groupList.data?.pages[0]?.groups ?? []}
                  />
                  <Show when={(groupList.data?.pages[0]?.total ?? 0) > 200}>
                    <p class="mt-2 text-xs text-muted-foreground">
                      The group picker offers the first 200 groups. Use the group's id in an
                      advanced condition for a larger tenant.
                    </p>
                  </Show>
                </div>
              </Show>
              <ErrorText error={create.error} />
              <div class="flex flex-wrap items-center gap-2 border-t border-border pt-4">
                <Button
                  type="submit"
                  disabled={
                    create.isPending || (membershipMode() === "directory" && !directoryGroupId())
                  }
                >
                  {create.isPending ? "Creating…" : "Create group"}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => navigate(`/t/${params.tenantId}/groups`)}
                >
                  Cancel
                </Button>
              </div>
            </div>
          </Panel>

          <div class="min-w-0 w-full shrink-0 space-y-5 lg:w-82">
            <Panel
              flush
              title="Devices"
              description={devicesDescription()}
              actions={
                <Badge variant="secondary" data-numeric>
                  {membershipMode() === "manual" ? devices().size : "derived"}
                </Badge>
              }
            >
              <Show
                when={membershipMode() === "manual"}
                fallback={
                  <p class="px-4 py-4 text-xs leading-relaxed text-muted-foreground sm:px-5">
                    {membershipMode() === "directory"
                      ? "Devices are added automatically from the linked directory group's members and their linked devices. You can review the derived membership after the group is created."
                      : "Membership is computed from the rules above. You can preview matches after the group is created."}
                  </p>
                }
              >
                <Show
                  when={devicePickerOpen()}
                  fallback={
                    <div class="flex items-center justify-between gap-3 px-4 py-4 sm:px-5">
                      <p class="text-xs text-muted-foreground">
                        Load the device list to choose manual members.
                      </p>
                      <Button size="xs" variant="outline" onClick={() => setDevicePickerOpen(true)}>
                        Load devices
                      </Button>
                    </div>
                  }
                >
                  <div class="p-4 sm:p-5">
                    <PagedPicker
                      options={devicePickerOptions()}
                      total={deviceList.data?.pages.at(-1)?.total}
                      search={deviceSearch()}
                      onSearch={setDeviceSearch}
                      label="Search devices"
                      placeholder="Search devices…"
                      loading={deviceList.isPending}
                      fetching={deviceList.isFetching}
                      error={deviceOptions().length === 0 ? deviceList.error : undefined}
                      onRetry={() => void deviceList.refetch()}
                      hasMore={deviceList.hasNextPage}
                      loadingMore={deviceList.isFetchingNextPage}
                      loadMoreError={deviceList.isFetchNextPageError}
                      onLoadMore={() => {
                        if (deviceList.hasNextPage && !deviceList.isFetchingNextPage)
                          void deviceList.fetchNextPage().catch(() => {});
                      }}
                      viewportHeight={256}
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
                        <label class="flex cursor-pointer items-center gap-2.5 accent-brand-solid px-2.5 text-xs transition-colors duration-150 ease-swift hover:bg-hover">
                          <Input
                            type="checkbox"
                            class="size-3.5 shrink-0"
                            checked={devices().has(option.id)}
                            onChange={() => toggle(devices, setDevices, option.id)}
                          />
                          <span class="min-w-0 flex-1 truncate">{option.name}</span>
                          <span class="shrink-0 font-mono text-xs text-muted-foreground">
                            {option.detail ?? ""}
                          </span>
                        </label>
                      )}
                    </PagedPicker>
                  </div>
                </Show>
              </Show>
            </Panel>
            <Panel
              flush
              title="Policies"
              description="Attach policies to deploy to members."
              actions={
                <Badge variant="secondary" data-numeric>
                  {policies().size}
                </Badge>
              }
            >
              <Show
                when={policyPickerOpen()}
                fallback={
                  <div class="flex items-center justify-between gap-3 px-4 py-4 sm:px-5">
                    <p class="text-xs text-muted-foreground">
                      Load the policy list to attach policies.
                    </p>
                    <Button size="xs" variant="outline" onClick={() => setPolicyPickerOpen(true)}>
                      Load policies
                    </Button>
                  </div>
                }
              >
                <div class="p-4 sm:p-5">
                  <PagedPicker
                    options={policyPickerOptions()}
                    total={policyList.data?.pages.at(-1)?.total}
                    search={policySearch()}
                    onSearch={setPolicySearch}
                    label="Search policies"
                    placeholder="Search policies…"
                    loading={policyList.isPending}
                    fetching={policyList.isFetching}
                    error={policyOptions().length === 0 ? policyList.error : undefined}
                    onRetry={() => void policyList.refetch()}
                    hasMore={policyList.hasNextPage}
                    loadingMore={policyList.isFetchingNextPage}
                    loadMoreError={policyList.isFetchNextPageError}
                    onLoadMore={() => {
                      if (policyList.hasNextPage && !policyList.isFetchingNextPage)
                        void policyList.fetchNextPage().catch(() => {});
                    }}
                    viewportHeight={256}
                    rowHeight={34}
                    empty={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No policies match that search.
                      </p>
                    }
                    emptyIdle={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">No policies yet.</p>
                    }
                  >
                    {(option) => (
                      <label class="flex cursor-pointer items-center gap-2.5 accent-brand-solid px-2.5 text-xs transition-colors duration-150 ease-swift hover:bg-hover">
                        <Input
                          type="checkbox"
                          class="size-3.5 shrink-0"
                          checked={policies().has(option.id)}
                          onChange={() => toggle(policies, setPolicies, option.id)}
                        />
                        <span class="min-w-0 flex-1 truncate">{option.name}</span>
                        <span class="shrink-0 text-xs tabular-nums text-muted-foreground">
                          {option.detail}
                        </span>
                      </label>
                    )}
                  </PagedPicker>
                </div>
              </Show>
            </Panel>
          </div>
        </form>
      </Page>
    </Show>
  );
}
