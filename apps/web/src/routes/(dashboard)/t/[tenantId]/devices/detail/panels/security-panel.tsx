import { useQuery } from "@tanstack/solid-query";
import { For, Show } from "solid-js";
import {
  SECURITY_EVENT_ACTION_LABELS,
  SECURITY_EVENT_SEVERITY_LABELS,
  SECURITY_POSTURE_LABELS,
} from "@mattrax/enterprise-domain/client";
import type { SecurityPosture } from "@mattrax/enterprise-domain/client";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import TimeHoverCard from "~/components/time-hover-card";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard, MetaRow } from "../device-detail-ui";
import type { ChipTone } from "../device-detail-ui";

const postureTone = (posture: SecurityPosture): ChipTone => {
  switch (posture) {
    case "protected":
      return "success";
    case "threat":
      return "danger";
    case "stopped":
    case "missing":
    case "unverified":
      return "warning";
    default:
      return "muted";
  }
};

const signatureLabel = (signature: string): string => {
  switch (signature) {
    case "verified":
      return "Signature verified";
    case "mismatch":
      return "Signature mismatch";
    default:
      return "Signature not verified";
  }
};

const signatureTone = (signature: string): ChipTone => {
  switch (signature) {
    case "verified":
      return "success";
    case "mismatch":
      return "danger";
    default:
      return "muted";
  }
};

const severityTone = (severity: string): ChipTone => {
  switch (severity) {
    case "critical":
    case "high":
      return "danger";
    case "medium":
      return "warning";
    default:
      return "muted";
  }
};

/**
 * Endpoint-protection state for one device. The panel is read-only: policy and
 * provider changes live on the fleet security page, and an agent report is the
 * only writer. A platform with no provable signal says so rather than showing a
 * reassuring empty card.
 */
export default function SecurityPanel(props: { tenantId?: string; deviceId?: string }) {
  const deps = useDevicePageDeps();
  const { QueryError, SkeletonRows } = deps.common;
  const { can } = deps.permissions.useCan();
  // Members no longer hold security.read, and an unauthorised query would turn
  // every device page into an error card. Hide the panel and skip the request.
  const allowed = () => can("security.read");
  const security = useQuery(() => ({
    ...enterpriseQueries.deviceSecurity(props.tenantId, props.deviceId),
    enabled: allowed(),
  }));
  const data = () => (allowed() && security.isSuccess ? security.data : undefined);

  if (!allowed()) return null;

  return (
    <DetailCard
      title="Endpoint security"
      description="Agent state and detections reported to Mattrax. An absent report is not proof a device is unprotected."
      action={
        <Show when={data()}>
          {(value) => (
            <Chip tone={postureTone(value().posture)}>
              {SECURITY_POSTURE_LABELS[value().posture]}
            </Chip>
          )}
        </Show>
      }
    >
      <Show
        when={data()}
        fallback={
          <Show when={security.isError} fallback={<SkeletonRows rows={4} />}>
            <QueryError error={security.error} onRetry={() => void security.refetch()} />
          </Show>
        }
      >
        {(value) => (
          <div class="space-y-4">
            <p class="text-xs leading-relaxed text-muted-foreground">{value().postureDetail}</p>
            <Show
              when={value().agent}
              fallback={
                <p class="text-xs text-muted-foreground">No agent report has been received.</p>
              }
            >
              {(agent) => (
                <dl class="grid">
                  <MetaRow label="Product">
                    {agent().product ?? "Unknown"}
                    {agent().version ? ` ${agent().version}` : ""}
                  </MetaRow>
                  <MetaRow label="Installed">{agent().installed ? "Yes" : "No"}</MetaRow>
                  <MetaRow label="Running">{agent().running ? "Yes" : "No"}</MetaRow>
                  <MetaRow label="Source">{agent().source}</MetaRow>
                  <MetaRow label="Last check-in">
                    <TimeHoverCard
                      label="Endpoint agent check-in"
                      value={agent().lastCheckInAt}
                      display="local"
                      fallback="Never"
                      class="w-auto"
                    />
                  </MetaRow>
                  <MetaRow label="Last detection">
                    <Show
                      when={agent().lastDetectionAt}
                      fallback={<span class="text-muted-foreground">None reported</span>}
                    >
                      <span class="flex items-center justify-end gap-2">
                        <TimeHoverCard
                          label="Last detection"
                          value={agent().lastDetectionAt}
                          display="local"
                          class="w-auto"
                        />
                        <Show when={agent().lastDetectionSeverity}>
                          {(severity) => <Chip tone={severityTone(severity())}>{severity()}</Chip>}
                        </Show>
                      </span>
                    </Show>
                  </MetaRow>
                </dl>
              )}
            </Show>
            <Show when={(value().products ?? []).length > 0}>
              <div class="space-y-2 border-t border-border pt-3">
                <p class="label-caps">Reported products</p>
                <ul class="space-y-2">
                  <For each={value().products ?? []}>
                    {(product) => (
                      <li class="rounded-lg border border-border p-2.5 text-xs">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                          <span class="min-w-0 truncate font-medium text-foreground">
                            {product.name}
                            <Show when={product.version}>{(v) => <> {v()}</>}</Show>
                          </span>
                          <span class="flex flex-wrap items-center gap-1.5">
                            <Chip tone={product.running ? "success" : "warning"}>
                              {product.running ? "Running" : "Stopped"}
                            </Chip>
                            <Chip tone={signatureTone(product.signature)}>
                              {signatureLabel(product.signature)}
                            </Chip>
                          </span>
                        </div>
                        <p class="mt-1 flex flex-wrap items-center gap-2 text-muted-foreground">
                          <Show when={product.vendor}>{(vendor) => <span>{vendor()}</span>}</Show>
                          <Show when={product.bundleId}>
                            {(bundle) => <span class="font-mono">{bundle()}</span>}
                          </Show>
                          <Show when={!product.known}>
                            <span class="text-warning-foreground">
                              Not in Mattrax's catalogue — not counted as protection
                            </span>
                          </Show>
                        </p>
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>
            <Show when={value().required}>
              <p class="rounded-lg bg-surface p-2.5 text-xs text-muted-foreground">
                This tenant requires endpoint protection. The device health rollup raises a warning
                when the agent is missing or not reporting.
              </p>
            </Show>
            <div class="space-y-2 border-t border-border pt-3">
              <p class="label-caps">Recent detections</p>
              <Show
                when={value().events.length > 0}
                fallback={
                  <p class="text-xs text-muted-foreground">No detections have been reported.</p>
                }
              >
                <ul class="space-y-2">
                  <For each={value().events}>
                    {(event) => (
                      <li class="rounded-lg border border-border p-2.5 text-xs">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                          <span class="min-w-0 truncate font-medium text-foreground">
                            {event.threatName}
                          </span>
                          <span class="flex items-center gap-1.5">
                            <Chip tone={severityTone(event.severity)}>
                              {SECURITY_EVENT_SEVERITY_LABELS[event.severity]}
                            </Chip>
                            <Chip tone="muted">{SECURITY_EVENT_ACTION_LABELS[event.action]}</Chip>
                          </span>
                        </div>
                        <p class="mt-1 flex flex-wrap items-center gap-2 text-muted-foreground">
                          <span>
                            <TimeHoverCard
                              label="Detection time"
                              value={event.occurredAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </span>
                          <Show when={event.product}>{(product) => <span>{product()}</span>}</Show>
                          <Show when={event.path}>
                            {(path) => <span class="break-all font-mono text-xs">{path()}</span>}
                          </Show>
                        </p>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </div>
            <p class="border-t border-border pt-3 text-xs leading-relaxed text-muted-foreground">
              {value().capability}: {value().capabilityDetail}
            </p>
          </div>
        )}
      </Show>
    </DetailCard>
  );
}
