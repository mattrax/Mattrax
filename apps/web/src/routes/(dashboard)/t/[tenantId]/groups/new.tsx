import { useParams } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { Option, Schema } from "effect";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import {
  CappedListNotice,
  ErrorText,
  Field,
  Page,
  PageHeader,
  Panel,
  QueryError,
} from "~/components/mdm/common";
import VirtualSelectionList from "~/components/mdm/virtual-selection-list";
import GroupRuleBuilder from "~/components/mdm/group-rules";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { Input } from "@mattrax/ui";
import { enterprise, enterpriseKeys, enterpriseQueries } from "~/lib/enterprise";
import type { DynamicGroupKind, DynamicGroupRules } from "~/lib/enterprise";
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

  // Collections load when the control that needs them opens, not when the
  // page mounts. Device and policy pickers are explicit; the criterion picker
  // and directory selector follow the selected membership mode.
  const [devicePickerOpen, setDevicePickerOpen] = createSignal(false);
  const [policyPickerOpen, setPolicyPickerOpen] = createSignal(false);

  const deviceList = useQuery(() => ({
    ...enterpriseQueries.list(params.tenantId, "device"),
    enabled: devicePickerOpen(),
  }));

  const policyList = useQuery(() => ({
    ...enterpriseQueries.list(params.tenantId, "policy"),
    enabled: policyPickerOpen(),
  }));

  // Offered by the group criterion picker. A new group has no id yet, so there
  // is nothing to exclude from the list.
  const groupList = useQuery(() => ({
    ...enterpriseQueries.list(params.tenantId, "group"),
    enabled: kind() === "dynamic",
  }));

  const directory = useQuery(() => ({
    ...enterpriseQueries.directory(params.tenantId),
    enabled: directoryMode(),
  }));

  const membershipMode = () => (directoryMode() ? "directory" : kind());

  // The directory query only starts once directory mode is selected. Pick its
  // first group when the list arrives, unless the operator already chose one.
  createEffect(
    () => ({ auto: directoryAutoSelect(), groups: directory.data?.groups }),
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
                  <select
                    class="h-8 rounded-lg px-2.5 pr-8 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/30"
                    value={directoryGroupId() ?? ""}
                    onChange={(e) => setDirectoryGroupId(e.currentTarget.value || null)}
                  >
                    <option value="">Choose a directory group</option>
                    <For each={directory.data?.groups ?? []}>
                      {(group) => (
                        <option value={group.id}>
                          {group.name} ({group.memberCount} member
                          {group.memberCount === 1 ? "" : "s"})
                        </option>
                      )}
                    </For>
                  </select>
                  <CappedListNotice
                    class="mt-2 text-xs"
                    label="directory groups"
                    loaded={directory.data?.groups.length ?? 0}
                    total={directory.data?.totalGroups ?? 0}
                  />
                </Field>
                <p class="rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                  Membership is recomputed whenever the directory group's members or a member's
                  linked devices change. Add devices by linking them to directory users on the
                  device page; the group's device list is read-only.
                </p>
                <Show
                  when={!directory.isError}
                  fallback={
                    <QueryError error={directory.error} onRetry={() => void directory.refetch()} />
                  }
                >
                  <Show
                    when={!directory.isPending}
                    fallback={
                      <p role="status" class="text-xs text-muted-foreground">
                        Loading directory groups…
                      </p>
                    }
                  >
                    <Show when={(directory.data?.groups.length ?? 0) === 0}>
                      <p class="text-xs text-muted-foreground">
                        No directory groups are synced yet. Connect Entra ID or SCIM in Settings
                        first.
                      </p>
                    </Show>
                  </Show>
                </Show>
              </Show>
              <Show when={kind() === "dynamic"}>
                <div class="animate-in rounded-lg border border-border bg-surface p-3 motion-reduce:animate-none fade-in-0 slide-in-from-top-1 duration-150 ease-swift">
                  <CappedListNotice
                    class="mb-2 text-xs"
                    label="groups"
                    loaded={groupList.data?.rows.length ?? 0}
                    total={groupList.data?.total ?? 0}
                  />
                  <GroupRuleBuilder
                    rules={rules()}
                    onChange={setRules}
                    groups={groupList.data?.rows ?? []}
                  />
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
                  <Show
                    when={(deviceList.data?.rows.length ?? 0) > 0}
                    fallback={
                      <Show
                        when={deviceList.isError}
                        fallback={
                          <p class="px-4 py-4 text-xs text-muted-foreground sm:px-5">
                            No devices enrolled yet.
                          </p>
                        }
                      >
                        <div class="p-4 sm:p-5">
                          <QueryError
                            error={deviceList.error}
                            onRetry={() => void deviceList.refetch()}
                          />
                        </div>
                      </Show>
                    }
                  >
                    <CappedListNotice
                      class="mx-4 my-2 text-xs sm:mx-5"
                      label="devices"
                      loaded={deviceList.data?.rows.length ?? 0}
                      total={deviceList.data?.total ?? 0}
                    />
                    <VirtualSelectionList items={deviceList.data?.rows ?? []}>
                      {(device) => (
                        <label class="flex cursor-pointer items-center gap-2.5 accent-brand-solid px-4 text-xs transition-colors duration-150 ease-swift hover:bg-hover sm:px-5">
                          <Input
                            type="checkbox"
                            class="size-3.5 shrink-0"
                            checked={devices().has(device.id)}
                            onChange={() => toggle(devices, setDevices, device.id)}
                          />
                          <span class="min-w-0 flex-1 truncate">{device.name}</span>
                          <span class="shrink-0 font-mono text-xs text-muted-foreground">
                            {device.serial ?? ""}
                          </span>
                        </label>
                      )}
                    </VirtualSelectionList>
                  </Show>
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
                <Show
                  when={(policyList.data?.rows.length ?? 0) > 0}
                  fallback={
                    <Show
                      when={policyList.isError}
                      fallback={
                        <p class="px-4 py-4 text-xs text-muted-foreground sm:px-5">
                          No policies yet.
                        </p>
                      }
                    >
                      <div class="p-4 sm:p-5">
                        <QueryError
                          error={policyList.error}
                          onRetry={() => void policyList.refetch()}
                        />
                      </div>
                    </Show>
                  }
                >
                  <CappedListNotice
                    class="mx-4 my-2 text-xs sm:mx-5"
                    label="policies"
                    loaded={policyList.data?.rows.length ?? 0}
                    total={policyList.data?.total ?? 0}
                  />
                  <div class="max-h-64 divide-y divide-border overflow-auto">
                    <For each={policyList.data?.rows ?? []}>
                      {(policy) => (
                        <label class="flex cursor-pointer items-center gap-2.5 accent-brand-solid px-4 py-2 text-xs transition-colors duration-150 ease-swift hover:bg-hover sm:px-5">
                          <Input
                            type="checkbox"
                            class="size-3.5 shrink-0"
                            checked={policies().has(policy.id)}
                            onChange={() => toggle(policies, setPolicies, policy.id)}
                          />
                          <span class="min-w-0 flex-1 truncate">{policy.name}</span>
                          <span class="shrink-0 text-xs tabular-nums text-muted-foreground">
                            priority {policy.priority}
                          </span>
                        </label>
                      )}
                    </For>
                  </div>
                </Show>
              </Show>
            </Panel>
          </div>
        </form>
      </Page>
    </Show>
  );
}
