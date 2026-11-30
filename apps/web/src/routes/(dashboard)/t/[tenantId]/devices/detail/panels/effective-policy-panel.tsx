import { For, Show } from "solid-js";
import { useDevicePageDeps } from "../../device-page-deps";
import { Chip, DetailCard } from "../device-detail-ui";
import type { ChipTone } from "../device-detail-ui";
import { audienceNames, exclusionLabel, scopeLabel } from "../policy";
import type { EffectivePolicy } from "../policy";

/**
 * Policies and setting kinds that resolve for the device. Delivery badges are
 * computed by the health controller and passed as one small callback, so the
 * panel needs no query or mutation objects.
 */
export default function EffectivePolicyPanel(props: {
  tenantId: string | undefined;
  data: EffectivePolicy | undefined;
  isError: boolean;
  error: unknown;
  onRetry: () => void;
  deliveryBadge: (policy: { policyId: string; kinds: ReadonlyArray<string> }) => {
    label: string;
    tone: ChipTone;
  };
}) {
  const { QueryError, SkeletonRows } = useDevicePageDeps().common;
  const resolved = () => props.data;

  return (
    <DetailCard
      title="Effective policy"
      description="Policies and setting kinds that resolve for this device right now."
      action={
        <span class="text-xs tabular-nums text-muted-foreground">
          {resolved()?.configurations.length ?? 0} resolved kinds
        </span>
      }
    >
      <Show
        when={resolved()}
        fallback={
          <Show when={props.isError} fallback={<SkeletonRows rows={4} />}>
            <QueryError error={props.error} onRetry={props.onRetry} />
          </Show>
        }
      >
        {(data) => (
          <div class="space-y-4">
            <Show
              when={data().policies.length > 0}
              fallback={
                <p class="text-xs text-muted-foreground">
                  No policy resolves for this device. Assign an included policy directly or through
                  a group.
                </p>
              }
            >
              <div class="space-y-2">
                <p class="label-caps flex flex-wrap items-center gap-2">Policies in effect</p>
                <ul class="divide-y divide-border">
                  <For each={data().policies}>
                    {(policy) => (
                      <li class="space-y-1 p-3 text-xs">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                          <a
                            class="min-w-0 font-medium text-foreground hover:underline"
                            href={`/t/${props.tenantId}/policies/${policy.policyId}`}
                          >
                            {policy.policyName}
                          </a>
                          <span class="flex shrink-0 flex-wrap items-center gap-1.5">
                            <Chip tone={props.deliveryBadge(policy).tone}>
                              {props.deliveryBadge(policy).label}
                            </Chip>
                            <Chip tone="muted">priority {policy.priority}</Chip>
                          </span>
                        </div>
                        <p class="text-xs text-muted-foreground">
                          {policy.kinds.length} setting
                          {policy.kinds.length === 1 ? "" : "s"} · {scopeLabel(policy.scope)}
                          <Show when={audienceNames(policy).length > 0}>
                            {" "}
                            via {audienceNames(policy).join(", ")}
                          </Show>
                        </p>
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>

            <Show
              when={data().configurations.length > 0}
              fallback={
                <p class="text-xs text-muted-foreground">
                  No resolved setting kinds are reported for this device yet.
                </p>
              }
            >
              <div class="space-y-2">
                <p class="label-caps flex flex-wrap items-center gap-2">Resolved settings</p>
                <ul class="divide-y divide-border">
                  <For each={data().configurations}>
                    {(configuration) => (
                      <li class="space-y-1 p-3 text-xs">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                          <span class="min-w-0 font-mono text-xs text-muted-foreground">
                            {configuration.kind}
                          </span>
                          <span class="flex shrink-0 flex-wrap items-center gap-1.5">
                            <Chip tone="muted">{scopeLabel(configuration.scope)}</Chip>
                            <Chip tone="muted">priority {configuration.priority}</Chip>
                          </span>
                        </div>
                        <p class="min-w-0">
                          <a
                            class="font-medium text-foreground hover:underline"
                            href={`/t/${props.tenantId}/policies/${configuration.policyId}`}
                          >
                            {configuration.policyName}
                          </a>
                          <Show when={audienceNames(configuration).length > 0}>
                            <span class="text-muted-foreground">
                              {" "}
                              via {audienceNames(configuration).join(", ")}
                            </span>
                          </Show>
                        </p>
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>

            <Show when={data().overridden.length > 0}>
              <div>
                <p class="label-caps flex flex-wrap items-center gap-2">Overridden policies</p>
                <ul class="mt-2 space-y-1">
                  <For each={data().overridden}>
                    {(override) => (
                      <li class="rounded-lg bg-warning/[0.07] p-2 text-xs text-warning">
                        <span class="font-medium">{override.policyName}</span> ({override.kind})
                        lost to {override.reason.replaceAll("-", " ")}.
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>

            <Show when={data().exclusions.length > 0}>
              <div>
                <p class="label-caps flex flex-wrap items-center gap-2">Exclusions</p>
                <ul class="mt-2 space-y-1">
                  <For each={data().exclusions}>
                    {(exclusion) => (
                      <li
                        class={
                          exclusion.effective
                            ? "rounded-lg bg-destructive/[0.07] p-2 text-xs text-destructive"
                            : "rounded-md bg-surface p-2 text-xs text-muted-foreground"
                        }
                      >
                        <span class="font-medium">{exclusion.policyName}</span>{" "}
                        {exclusionLabel(exclusion)}.{" "}
                        {exclusion.effective
                          ? "It removed an applicable assignment."
                          : "No applicable assignment to remove."}
                      </li>
                    )}
                  </For>
                </ul>
              </div>
            </Show>
          </div>
        )}
      </Show>
    </DetailCard>
  );
}
