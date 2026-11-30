import { For, Show } from "solid-js";
import {
  DeviceCommandInfo,
  WINDOWS_COMMAND_REQUEST_LABELS,
} from "@mattrax/enterprise-domain/client";
import { Button } from "@mattrax/ui";
import { commandStatusTone, isActiveCommandStatus } from "~/lib/device-activity";
import TimeHoverCard from "~/components/time-hover-card";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard } from "../device-detail-ui";

type CommandRow = typeof DeviceCommandInfo.Type;

/**
 * Client-paged command history. The controller decides whether the card is
 * worth showing and owns the paging window; this panel only renders it.
 */
export default function CommandHistoryPanel(props: {
  rows: ReadonlyArray<CommandRow>;
  total: number;
  isError: boolean;
  error: unknown;
  onRetry: () => void;
  hasOlder: boolean;
  truncated: boolean;
  fetchLimit: number;
  onShowOlder: () => void;
}) {
  const { QueryError } = useDevicePageDeps().common;

  return (
    <DetailCard flush title="Command history" description="Remote commands sent to this device.">
      <Show
        when={!props.isError}
        fallback={
          <div class="p-4 sm:p-5">
            <QueryError error={props.error} onRetry={props.onRetry} />
          </div>
        }
      >
        <ul class="max-h-72 divide-y divide-border overflow-auto">
          <For each={props.rows}>
            {(historyItem) => (
              <li class="px-4 py-2.5 text-xs sm:px-5">
                <div class="flex items-center justify-between gap-2">
                  <strong class="min-w-0 truncate font-medium text-foreground">
                    {WINDOWS_COMMAND_REQUEST_LABELS.get(historyItem.requestType) ??
                      historyItem.requestType}
                  </strong>
                  <Chip tone={commandStatusTone(historyItem.status)}>
                    {historyItem.statusLabel}
                  </Chip>
                </div>
                <Show when={historyItem.resultStatus || historyItem.resultDetail}>
                  <p class="mt-1 text-muted-foreground">
                    {historyItem.resultStatus ?? ""} {historyItem.resultDetail ?? ""}
                  </p>
                </Show>
                <Show
                  when={
                    historyItem.expiresAt && isActiveCommandStatus(historyItem.status)
                      ? historyItem.expiresAt
                      : undefined
                  }
                >
                  {(deadline) => (
                    <p class="mt-1 text-muted-foreground">
                      Deadline{" "}
                      <TimeHoverCard
                        label="Deadline"
                        value={deadline()}
                        display="local"
                        class="inline w-auto"
                      />
                    </p>
                  )}
                </Show>
                <p class="mt-1 text-muted-foreground">
                  <TimeHoverCard
                    label="Command created"
                    value={historyItem.createdAt}
                    display="local"
                    class="w-auto"
                  />
                </p>
              </li>
            )}
          </For>
        </ul>
        <div class="flex flex-wrap items-center justify-between gap-2 border-t border-border px-4 py-2.5 sm:px-5">
          <span class="text-xs tabular-nums text-muted-foreground">
            {props.rows.length} of {props.total}
            {props.truncated ? "+" : ""} command
            {props.total === 1 ? "" : "s"}
          </span>
          <Show when={props.hasOlder}>
            <Button variant="outline" size="sm" onClick={props.onShowOlder}>
              Show older commands
            </Button>
          </Show>
          <Show when={props.truncated}>
            <p class="basis-full text-xs text-muted-foreground">
              Showing the newest {props.fetchLimit} commands for this device.
            </p>
          </Show>
        </div>
      </Show>
    </DetailCard>
  );
}
