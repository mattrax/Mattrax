import { For, Show } from "solid-js";
import type { DeviceActivityEntry } from "@mattrax/enterprise-domain/client";
import { Button } from "@mattrax/ui";
import TimeHoverCard from "~/components/time-hover-card";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard } from "../device-detail-ui";
import type { ChipTone } from "../device-detail-ui";

/** Activity kind colours; kept pure so the panel can render from plain data. */
export function activityTone(kind: string): ChipTone {
  switch (kind) {
    case "command":
      return "brand";
    case "declaration":
      return "warning";
    case "certificate":
      return "success";
    default:
      return "muted";
  }
}

/**
 * The chronological device feed. Query state and paging stay in the page
 * controller; this panel receives the merged events and the two paging flags.
 */
export function ActivityPanel(props: {
  events: ReadonlyArray<DeviceActivityEntry>;
  loaded: boolean;
  isError: boolean;
  error: unknown;
  onRetry: () => void;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  isFetchNextPageError: boolean;
  onLoadMore: () => void;
}) {
  const { SkeletonRows, QueryError } = useDevicePageDeps().common;

  return (
    <DetailCard flush title="Activity" description="Newest first.">
      <Show
        when={props.loaded}
        fallback={
          <div class="p-4 sm:p-5">
            <Show when={props.isError} fallback={<SkeletonRows rows={5} />}>
              <QueryError error={props.error} onRetry={props.onRetry} />
            </Show>
          </div>
        }
      >
        <Show
          when={props.events.length > 0}
          fallback={
            <p class="px-4 py-6 text-xs text-muted-foreground sm:px-5">
              No activity has been recorded for this device yet.
            </p>
          }
        >
          <ul class="max-h-104 divide-y divide-border overflow-auto">
            <For each={props.events}>
              {(event) => (
                <li class="px-4 py-2.5 text-xs sm:px-5">
                  <div class="flex items-center justify-between gap-2">
                    <span class="flex min-w-0 items-center gap-1.5">
                      <Chip tone={activityTone(event.kind)}>
                        <span class="uppercase tracking-wide">{event.kind}</span>
                      </Chip>
                      <strong class="truncate font-medium text-foreground">{event.title}</strong>
                    </span>
                    <TimeHoverCard
                      label="Activity"
                      value={event.at}
                      focusable={false}
                      class="w-auto shrink-0 whitespace-nowrap text-xs text-muted-foreground"
                    />
                  </div>
                  <Show when={event.detail || event.status}>
                    <p class="mt-1 text-muted-foreground">
                      {[event.status, event.detail].filter(Boolean).join(" · ")}
                    </p>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <div class="flex flex-wrap items-center justify-between gap-2 border-t border-border px-4 py-2.5 sm:px-5">
          <span class="text-xs tabular-nums text-muted-foreground">
            {props.events.length}
            {props.hasNextPage ? "+" : ""} event
            {props.events.length === 1 ? "" : "s"}
          </span>
          <Show when={props.isFetchNextPageError}>
            <span role="status" class="text-xs text-destructive">
              Could not load older activity. Try again.
            </span>
          </Show>
          <Show
            when={props.hasNextPage}
            fallback={
              <span class="text-xs text-muted-foreground">All older activity is loaded.</span>
            }
          >
            <Button
              variant="outline"
              size="sm"
              disabled={props.isFetchingNextPage}
              onClick={props.onLoadMore}
            >
              {props.isFetchingNextPage ? "Loading older activity…" : "Load older activity"}
            </Button>
          </Show>
        </div>
      </Show>
    </DetailCard>
  );
}
