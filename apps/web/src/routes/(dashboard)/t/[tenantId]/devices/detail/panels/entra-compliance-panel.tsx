import { useQuery } from "@tanstack/solid-query";
import { For, Show } from "solid-js";
import { Chip, DetailCard } from "../device-detail-ui";
import { useDevicePageDeps } from "../../device-page-deps";

const STATE_TONE = {
  compliant: "success",
  "non-compliant": "danger",
  unknown: "warning",
  "not-applicable": "muted",
} as const;

const RULE_TONE = {
  compliant: "success",
  "non-compliant": "danger",
  unknown: "warning",
  "not-applicable": "muted",
} as const;

/**
 * The device's Entra compliance evaluation: the exact state the reporting
 * pipeline would send, the ordered rule results and every reason. It reads the
 * same preview endpoint the settings page shows, filtered to this device, so
 * the two views cannot disagree.
 */
export default function EntraCompliancePanel(props: {
  tenantId: string | undefined;
  deviceId: string | undefined;
}) {
  const deps = useDevicePageDeps();
  const { can } = deps.permissions.useCan();
  const readable = () => can("identity.read");
  const preview = useQuery(() =>
    deps.enterpriseQueries.entraCompliancePreview(props.tenantId, props.deviceId),
  );
  const status = () => preview.data?.devices[0];

  return (
    <Show when={readable()}>
      <DetailCard
        title="Entra compliance"
        description="What Mattrax would report to Microsoft Entra ID for this device, including the ordered rule results. Windows can be written through Graph once the tenant confirms its Azure app is an approved MDM app; Apple and Android remain a signed export until Microsoft partner onboarding."
        action={
          <Show when={status()}>
            {(value) => (
              <Chip tone={STATE_TONE[value().reportedState]}>
                {value().reportedState}
              </Chip>
            )}
          </Show>
        }
      >
        <Show
          when={status()}
          fallback={
            <Show
              when={preview.isLoading}
              fallback={
                <p class="text-xs text-muted-foreground">
                  {preview.isError
                    ? "Entra compliance preview is unavailable."
                    : "This device is not evaluated by the tenant's Entra compliance reporting."}
                </p>
              }
            >
              <p class="text-xs text-muted-foreground">Evaluating Entra compliance…</p>
            </Show>
          }
        >
          {(device) => (
            <div class="space-y-3 text-xs">
              <p class="text-muted-foreground">
                Platform <span class="text-foreground">{device().platform ?? "unknown"}</span> ·
                evaluated <span class="text-foreground">{device().state}</span>
                <Show when={device().state !== device().reportedState}>
                  {" "}· reported after grace{" "}
                  <span class="text-foreground">{device().reportedState}</span>
                </Show>
                {" "}· matched by {device().mapping.method}
              </p>
              <Show when={device().ruleStates.length > 0}>
                <div class="flex flex-wrap gap-1.5">
                  <For each={device().ruleStates}>
                    {(rule) => (
                      <Chip tone={RULE_TONE[rule.state]}>
                        {rule.id}: {rule.state}
                      </Chip>
                    )}
                  </For>
                </div>
              </Show>
              <Show
                when={device().reasons.length > 0}
                fallback={<p class="text-muted-foreground">No reasons were recorded.</p>}
              >
                <ul class="space-y-1.5">
                  <For each={device().reasons}>
                    {(item) => (
                      <li
                        class={
                          item.severity === "error"
                            ? "text-destructive"
                            : item.severity === "warning"
                              ? "text-warning"
                              : "text-muted-foreground"
                        }
                      >
                        <span class="font-medium">{item.code}</span> {item.label}
                        <span class="block text-xs opacity-80">
                          {item.source} · {item.severity}
                          {item.graceUntil
                            ? ` · grace until ${new Date(item.graceUntil).toLocaleString()}`
                            : ""}
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
              <Show when={device().lastError}>
                {(error) => (
                  <p class="rounded-lg border border-destructive/25 bg-destructive/[0.07] p-2 leading-relaxed text-destructive">
                    Last delivery failed: {error()}
                  </p>
                )}
              </Show>
            </div>
          )}
        </Show>
      </DetailCard>
    </Show>
  );
}
