import { For, Show } from "solid-js";
import type { AppleDeviceUsersResponse } from "@mattrax/enterprise-domain/client";
import { Badge, Button, Checkbox, NativeSelect } from "@mattrax/ui";
import TimeHoverCard from "~/components/time-hover-card";
import {
  appleUserBindingLabel,
  appleUserDisplayName,
  appleUserEnrollmentLabel,
  appleUserIdentitySourceLabel,
  appleUserLoginName,
  appleUserPushLabel,
  appleUserPushTone,
} from "~/lib/device-apple-users";
import PagedPicker from "~/components/mdm/paged-picker";
import type { PickerOption } from "~/components/mdm/paged-picker";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard } from "../device-detail-ui";

type AppleUser = AppleDeviceUsersResponse["users"][number];

/**
 * Linked directory users plus the Apple user channels. The page controller owns
 * the queries, dirty tracking and save mutations; this panel receives their
 * state and callbacks, so it can render with plain data in a test.
 */
export default function UsersPanel(props: {
  directoryUsers: ReadonlyArray<PickerOption>;
  directoryTotal: number | undefined;
  directorySearch: string;
  onDirectorySearch: (value: string) => void;
  directoryLoading: boolean;
  directoryFetching: boolean;
  directoryHasMore: boolean;
  directoryLoadingMore: boolean;
  directoryLoadMoreError: boolean;
  onLoadMoreDirectory: () => void;
  directoryIsError: boolean;
  directoryError: unknown;
  onRetryDirectory: () => void;
  selectedUsers: ReadonlySet<string>;
  writable: boolean;
  onToggleUser: (id: string) => void;
  savePending: boolean;
  saveError: unknown;
  onSave: () => void;
  usersMessage: string | null;
  proto: string | undefined;
  appleLoaded: boolean;
  appleUsers: ReadonlyArray<AppleUser>;
  appleEnrollmentMode: AppleDeviceUsersResponse["enrollmentMode"];
  appleIsError: boolean;
  appleError: unknown;
  onRetryApple: () => void;
  appleActionPending: boolean;
  appleActionError: unknown;
  onAppleAction: (input: { userId: string; action: "sync" | "refresh-profiles" }) => void;
  bindPending: boolean;
  bindError: unknown;
  onBindIdentity: (input: { platformUserId: string; userId: string }) => void;
  unbindPending: boolean;
  unbindError: unknown;
  onUnbindIdentity: (platformUserId: string) => void;
  appleMessage: string | null;
  canWrite: boolean;
}) {
  const deps = useDevicePageDeps();
  const { ErrorText, QueryError, SkeletonRows } = deps.common;
  const ReadOnlyNotice = deps.permissions.ReadOnlyNotice;
  // A channel bound to a person outside the loaded page still needs its own
  // option, otherwise the select renders blank for the current binding.
  const identityChoices = () => {
    const choices = new Map<string, PickerOption>(
      props.directoryUsers.map((option) => [option.id, option]),
    );

    for (const channel of props.appleUsers) {
      const identity = channel.identity;

      if (identity)
        choices.set(identity.userId, {
          id: identity.userId,
          name: identity.name,
          detail: identity.email,
        });
    }

    return [...choices.values()];
  };

  return (
    <DetailCard
      title="Users"
      description="User-assigned policies follow these directory users to this device."
    >
      <div class="space-y-3">
        <p class="rounded-md bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
          Device-scoped settings in a user-assigned policy stay on the device channel and affect
          every user on this device. User-scoped settings are delivered only to a linked, verified
          Apple user channel below. Windows applies device settings on its next check-in and has no
          per-login channel.
        </p>
        <PagedPicker
          options={props.directoryUsers}
          total={props.directoryTotal}
          search={props.directorySearch}
          onSearch={props.onDirectorySearch}
          label="Search directory people"
          placeholder="Search people by name or email…"
          loading={props.directoryLoading}
          fetching={props.directoryFetching}
          error={props.directoryError}
          onRetry={props.onRetryDirectory}
          hasMore={props.directoryHasMore}
          loadingMore={props.directoryLoadingMore}
          loadMoreError={props.directoryLoadMoreError}
          onLoadMore={props.onLoadMoreDirectory}
          viewportHeight={256}
          rowHeight={40}
          empty={
            <p class="px-2.5 py-3 text-xs text-muted-foreground">
              No directory users match that search.
            </p>
          }
          emptyIdle={
            <p class="px-2.5 py-3 text-xs text-muted-foreground">
              No directory users. Sync Entra or SCIM first.
            </p>
          }
        >
          {(option) => (
            <label class="flex items-center gap-2.5 px-2.5 text-xs transition-colors duration-140 ease-swift hover:bg-muted/30">
              <Checkbox
                checked={props.selectedUsers.has(option.id)}
                disabled={!props.writable}
                onCheckedChange={() => props.onToggleUser(option.id)}
              />
              <span class="min-w-0 flex-1">
                <span class="block truncate text-foreground">{option.name}</span>
                <span class="block truncate text-xs text-muted-foreground">{option.detail}</span>
              </span>
              <Show when={option.badge}>
                <Badge variant="outline" class="shrink-0">
                  {option.badge}
                </Badge>
              </Show>
            </label>
          )}
        </PagedPicker>
        <ErrorText error={props.saveError} />
        <Show when={props.usersMessage}>
          {(text) => (
            <p role="status" class="rounded-lg bg-success/[0.07] px-3 py-2 text-xs text-success">
              {text()}
            </p>
          )}
        </Show>
        <Show
          when={props.writable}
          fallback={
            <ReadOnlyNotice>Your role can view linked users but not change them.</ReadOnlyNotice>
          }
        >
          <Button disabled={props.savePending} onClick={props.onSave}>
            {props.savePending ? "Saving…" : "Save users"}
          </Button>
        </Show>

        <Show when={props.proto === "apple"}>
          <div class="space-y-2 border-t border-border/60 pt-3">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <span class="label-caps">Apple user channels</span>
              <Show when={props.appleLoaded}>
                <Badge variant="outline" class="shrink-0">
                  {appleUserEnrollmentLabel(props.appleEnrollmentMode)}
                </Badge>
              </Show>
            </div>
            <p class="text-xs leading-relaxed text-muted-foreground">
              Every macOS or Shared iPad login Apple manages over the user channel. A channel is
              created when the user signs in and authenticates with the device's MDM identity. Link
              a channel to a directory person to deliver user-scoped settings to that login;
              device-scoped settings stay on the device channel and are never replayed here.
            </p>
            <Show
              when={props.appleLoaded}
              fallback={
                <Show when={props.appleIsError} fallback={<SkeletonRows rows={2} />}>
                  <QueryError error={props.appleError} onRetry={props.onRetryApple} />
                </Show>
              }
            >
              <Show
                when={props.appleUsers.length > 0}
                fallback={
                  <p class="text-xs text-muted-foreground">
                    No user channels yet. A channel appears after the next user signs in to this Mac
                    or Shared iPad.
                  </p>
                }
              >
                <div class="divide-y divide-border">
                  <For each={props.appleUsers}>
                    {(user) => (
                      <div class="flex flex-wrap items-start gap-2 px-2.5 py-2">
                        <div class="min-w-0 flex-1">
                          <span class="flex items-center gap-1.5">
                            <span class="truncate text-xs text-foreground">
                              {appleUserDisplayName(user)}
                            </span>
                            <Chip tone="muted">{appleUserBindingLabel(user.binding)}</Chip>
                          </span>
                          <span class="block truncate text-xs text-muted-foreground">
                            {appleUserLoginName(user)} · Last check-in{" "}
                            <TimeHoverCard
                              label="Last check-in"
                              value={user.lastSeenAt}
                              display="local"
                              fallback="never"
                              class="inline w-auto"
                            />
                          </span>
                          <span class="mt-1 flex flex-wrap items-center gap-1.5 text-xs">
                            <Show
                              when={user.identity}
                              fallback={<Chip tone="muted">No directory identity</Chip>}
                            >
                              {(identity) => (
                                <>
                                  <Chip tone="success">Linked</Chip>
                                  <span class="min-w-0 truncate text-muted-foreground">
                                    {identity().name} · {identity().email}
                                  </span>
                                  <span class="text-subtle-foreground">
                                    · {appleUserIdentitySourceLabel(identity().source)}
                                  </span>
                                </>
                              )}
                            </Show>
                          </span>
                          <NativeSelect
                            class="mt-1.5 h-7 max-w-76"
                            value={user.identity?.userId ?? ""}
                            aria-label={`Directory identity for ${appleUserDisplayName(user)}`}
                            disabled={!props.canWrite || props.bindPending || props.unbindPending}
                            onChange={(event) => {
                              const userId = event.currentTarget.value;

                              if (userId)
                                props.onBindIdentity({
                                  platformUserId: user.platformUserId,
                                  userId,
                                });
                              else props.onUnbindIdentity(user.platformUserId);
                            }}
                          >
                            <option value="">No directory identity</option>
                            <For each={identityChoices()}>
                              {(person) => (
                                <option value={person.id}>
                                  {person.name} — {person.detail}
                                </option>
                              )}
                            </For>
                          </NativeSelect>
                          <span class="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
                            <Chip tone={appleUserPushTone(user.push)}>
                              {appleUserPushLabel(user.push)}
                            </Chip>
                            <span>
                              {user.profiles.length === 1
                                ? "1 profile"
                                : `${user.profiles.length} profiles`}
                            </span>
                          </span>
                        </div>
                        <div class="flex shrink-0 gap-1">
                          <Show when={user.actions.includes("sync")}>
                            <Button
                              variant="outline"
                              size="xs"
                              disabled={props.appleActionPending}
                              onClick={() =>
                                props.onAppleAction({
                                  userId: user.platformUserId,
                                  action: "sync",
                                })
                              }
                            >
                              Wake
                            </Button>
                          </Show>
                          <Show when={user.actions.includes("refresh-profiles")}>
                            <Button
                              variant="outline"
                              size="xs"
                              disabled={props.appleActionPending}
                              onClick={() =>
                                props.onAppleAction({
                                  userId: user.platformUserId,
                                  action: "refresh-profiles",
                                })
                              }
                            >
                              Refresh profiles
                            </Button>
                          </Show>
                        </div>
                      </div>
                    )}
                  </For>
                </div>
              </Show>
            </Show>
            <ErrorText error={props.appleActionError ?? props.bindError ?? props.unbindError} />
            <Show when={props.appleMessage}>
              {(text) => (
                <p
                  role="status"
                  class="rounded-lg bg-success/[0.07] px-3 py-2 text-xs text-success"
                >
                  {text()}
                </p>
              )}
            </Show>
            <Show when={!props.writable}>
              <p class="text-xs text-muted-foreground">
                Your role can view user channels but not wake them or queue a profile refresh.
              </p>
            </Show>
          </div>
        </Show>
      </div>
    </DetailCard>
  );
}
