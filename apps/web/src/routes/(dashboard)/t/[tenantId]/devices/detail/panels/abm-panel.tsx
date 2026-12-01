import { Show } from "solid-js";
import type { AbmDeviceInfo } from "@mattrax/enterprise-domain/client";
import { Button } from "@mattrax/ui";
import TimeHoverCard from "~/components/time-hover-card";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard } from "../device-detail-ui";

/**
 * Apple Business Manager state for one serial. Queries, assignment mutations
 * and the ADE URL live in the page controller; this card renders only their
 * current values and callbacks.
 */
export default function AbmPanel(props: {
  tenantId: string | undefined;
  writable: boolean;
  configured: boolean;
  device: AbmDeviceInfo | undefined;
  deviceIsError: boolean;
  deviceError: unknown;
  onRetryDevice: () => void;
  assignPending: boolean;
  assignError: unknown;
  onAssign: () => void;
  profilePending: boolean;
  profileError: unknown;
  onCreateProfile: () => void;
  adeUrl: string | null;
}) {
  const { ErrorText, QueryError } = useDevicePageDeps().common;

  return (
    <DetailCard
      title="Apple Business Manager"
      description="Automated Device Enrollment state for this serial."
    >
      <div class="space-y-3 text-xs">
        <Show
          when={props.configured && props.device}
          fallback={
            <Show
              when={props.deviceIsError}
              fallback={
                <p class="text-muted-foreground">
                  {!props.configured
                    ? "Apple Business Manager is not connected for this tenant."
                    : "This serial is not in the tenant's Apple Business Manager inventory."}{" "}
                  <a
                    class="font-medium text-foreground underline underline-offset-2"
                    href={`/t/${props.tenantId}/settings/management/apple`}
                  >
                    Open Apple Business Manager settings
                  </a>
                  .
                </p>
              }
            >
              <QueryError error={props.deviceError} onRetry={props.onRetryDevice} />
            </Show>
          }
        >
          {(abm) => (
            <>
              <div class="flex flex-wrap items-center gap-2">
                <Chip tone="muted">
                  <span class="capitalize">{abm().enrollmentState.toLowerCase()}</span>
                </Chip>
                <Chip tone="muted">
                  <span class="capitalize">profile {abm().profileStatus}</span>
                </Chip>
                <Show when={abm().deviceFamily}>
                  <span class="text-xs text-muted-foreground">{abm().deviceFamily}</span>
                </Show>
                <Show when={abm().os}>
                  <span class="text-xs text-muted-foreground">{abm().os}</span>
                </Show>
              </div>
              <Show when={abm().assignedProfileUuid}>
                <p class="break-all font-mono text-xs text-muted-foreground">
                  ADE profile {abm().assignedProfileUuid}
                </p>
              </Show>
              <Show when={abm().assignedServerId}>
                <p class="break-all font-mono text-xs text-muted-foreground">
                  MDM server {abm().assignedServerId}
                </p>
              </Show>
              <p class="text-xs text-muted-foreground">
                Last ABM update{" "}
                <TimeHoverCard
                  label="Last ABM update"
                  value={abm().lastSeenAt}
                  display="local"
                  class="inline w-auto"
                />
              </p>
              <div class="flex flex-wrap gap-2">
                <Show when={abm().enrollmentState !== "ASSIGNED" && props.writable}>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={props.assignPending}
                    onClick={props.onAssign}
                  >
                    {props.assignPending ? "Assigning…" : "Assign to Mattrax"}
                  </Button>
                </Show>
                <Show when={abm().enrollmentState === "ASSIGNED" && props.writable}>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={props.profilePending}
                    onClick={props.onCreateProfile}
                  >
                    {props.profilePending ? "Creating link…" : "Get ADE profile link"}
                  </Button>
                </Show>
              </div>
              <Show when={props.adeUrl}>
                {(url) => (
                  <p class="break-all rounded-md bg-surface p-2 font-mono text-xs text-muted-foreground">
                    {url()}
                  </p>
                )}
              </Show>
              <ErrorText error={props.assignError ?? props.profileError} />
            </>
          )}
        </Show>
      </div>
    </DetailCard>
  );
}
