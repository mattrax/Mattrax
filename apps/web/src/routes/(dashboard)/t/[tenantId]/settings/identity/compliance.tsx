import { useParams } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { Button, Checkbox, Input, LoadingState, NativeSelect } from "@mattrax/ui";
import { ErrorText, Panel } from "~/components/mdm/common";
import { enterprise, enterpriseKeys, enterpriseQueries } from "~/lib/enterprise";
import { useCan } from "~/lib/permissions";
import { toast } from "~/components/toast";

type Platform = "macos" | "ios" | "ipados" | "windows" | "android";
type HealthLevel = "healthy" | "attention" | "missing" | "critical" | "unknown";

const PLATFORM_LABELS: Record<Platform, string> = {
  macos: "macOS",
  ios: "iOS",
  ipados: "iPadOS",
  windows: "Windows",
  android: "Android",
};

const HEALTH_LEVELS: ReadonlyArray<HealthLevel> = [
  "healthy",
  "attention",
  "missing",
  "critical",
  "unknown",
];

const HEALTH_LABELS: Record<HealthLevel, string> = {
  healthy: "Healthy",
  attention: "Attention",
  missing: "MIA",
  critical: "Critical",
  unknown: "Unknown",
};

const STATE_TONE = {
  compliant: "border-success/30 bg-success/10 text-success",
  "non-compliant": "border-destructive/30 bg-destructive/10 text-destructive",
  unknown: "border-warning/30 bg-warning/10 text-warning",
  "not-applicable": "border-border bg-surface text-muted-foreground",
} satisfies Record<string, string>;

const SYNC_INTERVALS = [
  { minutes: 0, label: "Manual only" },
  { minutes: 60, label: "Hourly" },
  { minutes: 1440, label: "Daily" },
] as const;

export default function EntraCompliancePage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("identity.write");

  const status = useQuery(() => enterpriseQueries.entraCompliance(params.tenantId));
  const preview = useQuery(() => enterpriseQueries.entraCompliancePreview(params.tenantId));

  const [grace, setGrace] = createSignal(0);
  const [interval, setInterval] = createSignal(0);
  const [platforms, setPlatforms] = createSignal<ReadonlySet<Platform>>(new Set());
  const [healthLevels, setHealthLevels] = createSignal<ReadonlySet<HealthLevel>>(new Set());

  createEffect(
    () => status.data,
    (data) => {
      if (!data) return;

      setGrace(data.gracePeriodMinutes);
      setInterval(data.syncIntervalMinutes);
      setPlatforms(new Set(data.platforms as ReadonlyArray<Platform>));
      setHealthLevels(new Set(data.compliantHealthLevels as ReadonlyArray<HealthLevel>));
    },
  );

  const invalidate = async () => {
    await qc.invalidateQueries({ queryKey: enterpriseKeys.entraCompliance(params.tenantId) });
    await qc.invalidateQueries({
      queryKey: enterpriseKeys.entraCompliancePreview(params.tenantId),
    });
  };

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (patch: Parameters<typeof enterprise.patchEntraCompliance>[1]) =>
      enterprise.patchEntraCompliance(params.tenantId, patch),
    onSettled: () => void invalidate(),
  }));

  const sync = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncEntraCompliance(params.tenantId),
    onSuccess: (result) => {
      toast.success(
        result.reported > 0 ? "Compliance sent to Entra" : "No compliance changes to send",
        {
          description: `${result.evaluated} evaluated · ${result.changed} changed · ${result.reported} reported · ${result.failed} failed`,
        },
      );
      void invalidate();
    },
  }));

  const togglePlatform = (platform: Platform, enabled: boolean) => {
    const next = new Set(platforms());

    if (enabled) next.add(platform);
    else next.delete(platform);

    setPlatforms(next);
    save.mutate({ platforms: [...next] });
  };

  const toggleHealthLevel = (level: HealthLevel, enabled: boolean) => {
    const next = new Set(healthLevels());

    if (enabled) next.add(level);
    else next.delete(level);

    setHealthLevels(next);
    save.mutate({ compliantHealthLevels: [...next] });
  };

  const intervalOptions = () => {
    const minutes = status.data?.syncIntervalMinutes ?? 0;

    return SYNC_INTERVALS.some((option) => option.minutes === minutes)
      ? SYNC_INTERVALS
      : [...SYNC_INTERVALS, { minutes, label: `${minutes} minutes` }];
  };

  return (
    <div class="grid gap-5">
      <Panel
        title="Entra compliance reporting"
        description="Publish the same per-device result the device page shows so Conditional Access can gate access. Windows can update the Entra device object through Graph; Apple and Android need Microsoft's partner compliance onboarding, so their result is exported for a bridge until that exists."
      >
        <Show
          when={status.data}
          fallback={
            <Show
              when={status.isError}
              fallback={<LoadingState label="Loading Entra compliance settings…" size={16} />}
            >
              <ErrorText error={status.error} />
            </Show>
          }
        >
          {(value) => (
            <>
              <Show when={!value().entraLinked}>
                <p class="mb-4 rounded-lg border border-warning/30 bg-warning/10 p-3 text-xs leading-relaxed text-warning">
                  Connect Microsoft Entra ID under Settings → Identity before reporting. Preview
                  still shows what would be sent.
                </p>
              </Show>

              <div class="flex flex-col gap-3 rounded-lg border border-border bg-surface/40 p-3.5 sm:flex-row sm:items-center sm:justify-between">
                <label class="flex items-center gap-2 text-xs font-medium text-foreground">
                  <Checkbox
                    checked={value().enabled}
                    disabled={!writable() || save.isPending}
                    onCheckedChange={(checked) => save.mutate({ enabled: checked === true })}
                    aria-label="Enable Entra compliance reporting"
                  />
                  Report device compliance to Entra ID
                </label>
                <div class="flex flex-wrap items-center gap-2">
                  <Button
                    variant="outline"
                    size="sm"
                    pending={sync.isPending}
                    disabled={!writable() || !value().enabled}
                    onClick={() => sync.mutate()}
                  >
                    Run now
                  </Button>
                </div>
              </div>

              <div class="mt-4 grid gap-4 md:grid-cols-2">
                <div class="rounded-lg border border-border p-3.5">
                  <p class="text-xs font-medium text-foreground">Platforms</p>
                  <p class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                    A disabled platform is reported as not-applicable, never compliant.
                  </p>
                  <div class="mt-3 grid gap-2">
                    <For each={Object.entries(PLATFORM_LABELS)}>
                      {([platform, label]) => (
                        <label class="flex items-start gap-2 text-xs">
                          <Checkbox
                            class="mt-0.5"
                            checked={platforms().has(platform as Platform)}
                            disabled={!writable() || save.isPending}
                            onCheckedChange={(checked) =>
                              togglePlatform(platform as Platform, checked === true)
                            }
                            aria-label={`Report ${label} compliance`}
                          />
                          <span>
                            <span class="block font-medium text-foreground">{label}</span>
                            <Show
                              when={value().capabilities.find(
                                (capability) => capability.platform === platform,
                              )}
                            >
                              {(capability) => (
                                <span class="block text-muted-foreground">
                                  {capability().partnerRequired
                                    ? "Partner compliance API needed"
                                    : "Graph device object"}
                                  {" · "}
                                  {capability().limitation}
                                </span>
                              )}
                            </Show>
                          </span>
                        </label>
                      )}
                    </For>
                  </div>
                </div>

                <div class="rounded-lg border border-border p-3.5">
                  <p class="text-xs font-medium text-foreground">Compliant health levels</p>
                  <p class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                    Health levels this tenant treats as compliant. Every other level is
                    non-compliant with the device's health reasons attached.
                  </p>
                  <div class="mt-3 flex flex-wrap gap-x-4 gap-y-2">
                    <For each={HEALTH_LEVELS}>
                      {(level) => (
                        <label class="flex items-center gap-2 text-xs">
                          <Checkbox
                            checked={healthLevels().has(level)}
                            disabled={!writable() || save.isPending}
                            onCheckedChange={(checked) =>
                              toggleHealthLevel(level, checked === true)
                            }
                            aria-label={`Treat ${HEALTH_LABELS[level]} as compliant`}
                          />
                          {HEALTH_LABELS[level]}
                        </label>
                      )}
                    </For>
                  </div>
                </div>
              </div>

              <div class="mt-4 grid gap-3 rounded-lg border border-border bg-surface/40 p-3.5 sm:grid-cols-2">
                <label class="flex items-start gap-2 text-xs">
                  <Checkbox
                    class="mt-0.5"
                    checked={value().includeOsPolicy}
                    disabled={!writable() || save.isPending}
                    onCheckedChange={(checked) =>
                      save.mutate({ includeOsPolicy: checked === true })
                    }
                    aria-label="Include the tenant OS minimum rule"
                  />
                  <span>
                    <span class="block font-medium text-foreground">Include OS minimum rule</span>
                    <span class="block text-muted-foreground">
                      A device below its configured OS minimum is non-compliant. An unavailable
                      update feed does not downgrade it.
                    </span>
                  </span>
                </label>
                <label class="flex items-start gap-2 text-xs">
                  <Checkbox
                    class="mt-0.5"
                    checked={value().unknownIsNonCompliant}
                    disabled={!writable() || save.isPending}
                    onCheckedChange={(checked) =>
                      save.mutate({ unknownIsNonCompliant: checked === true })
                    }
                    aria-label="Treat unknown evidence as non-compliant"
                  />
                  <span>
                    <span class="block font-medium text-foreground">Unknown is non-compliant</span>
                    <span class="block text-muted-foreground">
                      Block devices Mattrax cannot evaluate instead of reporting unknown.
                    </span>
                  </span>
                </label>
                <label class="flex items-start gap-2 text-xs">
                  <Checkbox
                    class="mt-0.5"
                    checked={value().reportWindowsGraph}
                    disabled={!writable() || save.isPending}
                    onCheckedChange={(checked) =>
                      save.mutate({ reportWindowsGraph: checked === true })
                    }
                    aria-label="Update Windows Entra device objects through Graph"
                  />
                  <span>
                    <span class="block font-medium text-foreground">Windows through Graph</span>
                    <span class="block text-muted-foreground">
                      Set isCompliant/isManaged on the matched Entra device object. Requires
                      Device.ReadWrite.All and an approved Windows MDM app.
                    </span>
                  </span>
                </label>
                <label class="flex items-start gap-2 text-xs">
                  <Checkbox
                    class="mt-0.5"
                    checked={value().reportWebhook}
                    disabled={!writable() || save.isPending}
                    onCheckedChange={(checked) => save.mutate({ reportWebhook: checked === true })}
                    aria-label="Export compliance transitions to webhooks"
                  />
                  <span>
                    <span class="block font-medium text-foreground">Export transitions</span>
                    <span class="block text-muted-foreground">
                      Deliver <code>device.entra_compliance_changed</code> to subscribed webhooks
                      for an operator bridge. This is not Conditional Access by itself.
                    </span>
                  </span>
                </label>
              </div>

              <div class="mt-4 grid gap-3 sm:grid-cols-2">
                <label class="grid gap-1 text-xs font-medium text-foreground">
                  Grace period before a downgrade (minutes)
                  <Input
                    type="number"
                    min={0}
                    max={10080}
                    value={grace()}
                    disabled={!writable() || save.isPending}
                    onInput={(event) => setGrace(Number(event.currentTarget.value))}
                  />
                </label>
                <label class="grid gap-1 text-xs font-medium text-foreground">
                  Automatic evaluation
                  <NativeSelect
                    value={String(interval())}
                    disabled={!writable() || save.isPending}
                    onChange={(event) => setInterval(Number(event.currentTarget.value))}
                  >
                    <For each={intervalOptions()}>
                      {(option) => <option value={option.minutes}>{option.label}</option>}
                    </For>
                  </NativeSelect>
                </label>
              </div>
              <div class="mt-3 flex flex-wrap items-center gap-2">
                <Button
                  size="sm"
                  pending={save.isPending}
                  disabled={!writable() || save.isPending}
                  onClick={() =>
                    save.mutate({
                      gracePeriodMinutes: grace(),
                      syncIntervalMinutes: interval(),
                    })
                  }
                >
                  Save timing
                </Button>
                <span class="text-xs text-muted-foreground">
                  Last run{" "}
                  {value().lastRunAt ? new Date(value().lastRunAt!).toLocaleString() : "never"} ·
                  Next{" "}
                  {value().nextSyncAt ? new Date(value().nextSyncAt!).toLocaleString() : "manual"}
                </span>
              </div>
              <Show when={value().lastError}>
                {(error) => (
                  <p class="mt-3 rounded-lg border border-destructive/25 bg-destructive/[0.07] p-3 text-xs leading-relaxed text-destructive">
                    {error()}
                  </p>
                )}
              </Show>
              <ErrorText error={status.error ?? save.error ?? sync.error} />
            </>
          )}
        </Show>
      </Panel>

      <Panel
        title="What would be sent"
        description="Live evaluation of this tenant's devices. It never calls Graph or a webhook, so it is safe to inspect before enabling reporting."
      >
        <Show
          when={preview.data}
          fallback={
            <Show
              when={preview.isError}
              fallback={<LoadingState label="Evaluating device compliance…" size={16} />}
            >
              <ErrorText error={preview.error} />
            </Show>
          }
        >
          {(value) => (
            <>
              <Show
                when={value().devices.length > 0}
                fallback={<p class="text-xs text-muted-foreground">No devices to evaluate.</p>}
              >
                <div class="overflow-x-auto rounded-lg border border-border">
                  <table class="w-full text-left text-xs">
                    <thead class="border-b border-border bg-surface/60 text-muted-foreground">
                      <tr>
                        <th class="px-3 py-2 font-medium">Device</th>
                        <th class="px-3 py-2 font-medium">Platform</th>
                        <th class="px-3 py-2 font-medium">State</th>
                        <th class="px-3 py-2 font-medium">Reasons</th>
                        <th class="px-3 py-2 font-medium">Match</th>
                      </tr>
                    </thead>
                    <tbody class="divide-y divide-border/60">
                      <For each={value().devices}>
                        {(device) => (
                          <tr>
                            <td class="px-3 py-2 text-foreground">{device.name}</td>
                            <td class="px-3 py-2 text-muted-foreground">
                              {device.platform ?? "unknown"}
                            </td>
                            <td class="px-3 py-2">
                              <span
                                class={`inline-flex rounded-full border px-2 py-0.5 font-medium ${STATE_TONE[device.reportedState] ?? ""}`}
                              >
                                {device.reportedState}
                              </span>
                              <Show when={device.state !== device.reportedState}>
                                <span class="ml-1 text-muted-foreground">
                                  ({device.state} before grace)
                                </span>
                              </Show>
                            </td>
                            <td class="px-3 py-2 text-muted-foreground">
                              {device.reasons.map((reason) => reason.code).join(", ") || "—"}
                            </td>
                            <td class="px-3 py-2 text-muted-foreground">{device.mapping.method}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
                <Show when={value().truncated}>
                  <p class="mt-2 text-xs text-muted-foreground">
                    Showing the first {value().devices.length} devices.
                  </p>
                </Show>
              </Show>
            </>
          )}
        </Show>
      </Panel>
    </div>
  );
}
