import { For, Show } from "solid-js";
import { Button, NativeSelect } from "@mattrax/ui";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard } from "../device-detail-ui";
import { membershipDescription, membershipLabel, membershipTone } from "../policy";

type MembershipRow = {
  id: string;
  name: string;
  kind?: "manual" | "dynamic" | "directory";
  source?: string;
};

/**
 * Group membership with the manual-group picker. The page controller owns the
 * search query, optimistic cache writes and mutation serialization.
 */
export default function GroupsPanel(props: {
  tenantId: string | undefined;
  loaded: boolean;
  resolved: boolean;
  isError: boolean;
  error: unknown;
  onRetry: () => void;
  rows: ReadonlyArray<MembershipRow>;
  writable: boolean;
  membershipBusy: boolean;
  onRemove: (groupId: string) => void;
  directoryLoaded: boolean;
  /** Rows loaded from the group page versus the tenant total. */
  directoryLoadedCount: number;
  directoryTotal: number;
  joinableGroups: ReadonlyArray<{ id: string; name: string }>;
  selectedGroupId: string;
  onSelectGroupId: (id: string) => void;
  onAdd: (groupId: string) => void;
  addPending: boolean;
  directoryError: unknown;
  actionError: unknown;
}) {
  const deps = useDevicePageDeps();
  const { ErrorText, QueryError, SkeletonRows } = deps.common;
  const ReadOnlyNotice = deps.permissions.ReadOnlyNotice;

  return (
    <DetailCard
      title="Groups"
      description="Direct membership and the dynamic groups whose rules currently include this device."
    >
      <div class="space-y-3">
        <Show
          when={props.loaded}
          fallback={
            <Show when={props.isError} fallback={<SkeletonRows rows={3} />}>
              <QueryError error={props.error} onRetry={props.onRetry} />
            </Show>
          }
        >
          <Show
            when={props.resolved}
            fallback={
              <div class="space-y-2 rounded-lg bg-warning/[0.07] p-3 text-xs text-warning">
                <p>
                  This device was not returned by the tenant search index, so its group membership
                  could not be resolved.
                </p>
                <Button variant="outline" size="xs" onClick={props.onRetry}>
                  Try again
                </Button>
              </div>
            }
          >
            <Show
              when={props.rows.length > 0}
              fallback={
                <p class="text-xs text-muted-foreground">
                  No group includes this device. Add it to a manual group below.
                </p>
              }
            >
              <ul class="divide-y divide-border">
                <For each={props.rows}>
                  {(group) => (
                    <li class="flex items-start justify-between gap-3 rounded-md p-2.5 transition-colors duration-140 ease-swift hover:bg-hover">
                      <div class="min-w-0">
                        <a
                          class="font-medium text-foreground hover:underline"
                          href={`/t/${props.tenantId}/groups/${group.id}`}
                        >
                          {group.name}
                        </a>
                        <div class="mt-1 flex flex-wrap items-center gap-1.5">
                          <Show when={group.kind} fallback={<Chip tone="muted">Group</Chip>}>
                            {(kind) => (
                              <Chip tone={membershipTone(kind())}>{membershipLabel(kind())}</Chip>
                            )}
                          </Show>
                          <span class="text-xs text-muted-foreground">
                            {membershipDescription(group.kind)}
                          </span>
                        </div>
                      </div>
                      <Show
                        when={
                          props.writable && group.kind === "manual" && group.source !== "directory"
                        }
                      >
                        <Button
                          variant="ghost"
                          size="xs"
                          disabled={props.membershipBusy}
                          onClick={() => props.onRemove(group.id)}
                        >
                          Remove
                        </Button>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </Show>
        </Show>

        <Show
          when={props.writable}
          fallback={
            <ReadOnlyNotice>Your role can view group membership but not change it.</ReadOnlyNotice>
          }
        >
          <Show when={props.directoryLoaded} fallback={<SkeletonRows rows={1} />}>
            <Show when={props.directoryLoadedCount < props.directoryTotal}>
              <p class="border-t border-border pt-3 text-xs leading-relaxed text-warning-foreground">
                Showing the first {props.directoryLoadedCount} of {props.directoryTotal} groups;
                this picker loads one page.
              </p>
            </Show>
            <Show
              when={props.joinableGroups.length > 0}
              fallback={
                <p class="border-t border-border pt-3 text-xs text-muted-foreground">
                  Every manual group already includes this device.
                </p>
              }
            >
              <div class="flex flex-col gap-2 border-t border-border pt-3 sm:flex-row">
                <label class="sr-only" for="device-group-select">
                  Add this device to a group
                </label>
                <NativeSelect
                  id="device-group-select"
                  class="h-7 w-auto"
                  disabled={props.membershipBusy}
                  value={props.selectedGroupId}
                  onChange={(event) => props.onSelectGroupId(event.currentTarget.value)}
                >
                  <option value="">Add to group…</option>
                  <For each={props.joinableGroups}>
                    {(group) => <option value={group.id}>{group.name}</option>}
                  </For>
                </NativeSelect>
                <Button
                  size="sm"
                  disabled={!props.selectedGroupId || props.membershipBusy}
                  onClick={() => props.onAdd(props.selectedGroupId)}
                >
                  {props.addPending ? "Adding…" : "Add"}
                </Button>
              </div>
            </Show>
          </Show>
        </Show>
        <QueryError error={props.directoryError} />
        <ErrorText error={props.actionError} />
      </div>
    </DetailCard>
  );
}
