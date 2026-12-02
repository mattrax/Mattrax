import { useParams } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { Button, Checkbox, Input, LoadingState, NativeSelect } from "@mattrax/ui";
import {
  ENTRA_COMPLIANCE_RULE_LABELS,
  completeEntraComplianceRule,
} from "@mattrax/enterprise-domain/client";
import type {
  EntraComplianceRule,
  EntraComplianceRuleId,
} from "@mattrax/enterprise-domain/client";
import { ErrorText, Panel } from "~/components/mdm/common";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import {
  addEntraComplianceRule,
  availableEntraComplianceRuleIds,
  entraComplianceRuleNeedsThreshold,
  entraComplianceRuleThresholdUnit,
  moveEntraComplianceRule,
  removeEntraComplianceRule,
  setEntraComplianceRuleGrace,
  setEntraComplianceRuleTarget,
  setEntraComplianceRuleThreshold,
  toggleEntraComplianceRule,
} from "~/lib/entra-compliance-rules";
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

  const PREVIEW_PAGE_SIZE = 25;

  const status = useQuery(() => enterpriseQueries.entraCompliance(params.tenantId));
  const [previewOffset, setPreviewOffset] = createSignal(0);
  const preview = useQuery(() =>
    enterpriseQueries.entraCompliancePreview(params.tenantId, undefined, {
      limit: PREVIEW_PAGE_SIZE,
      offset: previewOffset(),
    }),
  );

  const [grace, setGrace] = createSignal(0);
  const [interval, setInterval] = createSignal(0);
  const [platforms, setPlatforms] = createSignal<ReadonlySet<Platform>>(new Set());
  const [healthLevels, setHealthLevels] = createSignal<ReadonlySet<HealthLevel>>(new Set());
  const [rules, setRules] = createSignal<ReadonlyArray<EntraComplianceRule>>([]);
  const [newRuleId, setNewRuleId] = createSignal<EntraComplianceRuleId | "">("");
  const [initialisedVersion, setInitialisedVersion] = createSignal<string | null>(null);

  createEffect(
    () => status.data,
    (data) => {
      if (!data) return;

      // Refetches should not overwrite a draft. Only a new saved configuration
      // (a changed updatedAt) re-initialises the editor.
      const version = data.updatedAt ?? "unsaved";
      if (initialisedVersion() === version) return;

      setInitialisedVersion(version);
      setGrace(data.gracePeriodMinutes);
      setInterval(data.syncIntervalMinutes);
      setPlatforms(new Set(data.platforms as ReadonlyArray<Platform>));
      setHealthLevels(new Set(data.compliantHealthLevels as ReadonlyArray<HealthLevel>));
      setRules(data.rules.map(completeEntraComplianceRule));
    },
  );

  const invalidate = async () => {
    await qc.invalidateQueries({ queryKey: enterpriseKeys.entraCompliance(params.tenantId) });
    await qc.invalidateQueries({
      queryKey: enterpriseKeys.entraCompliancePreview(params.tenantId, undefined, {
        limit: PREVIEW_PAGE_SIZE,
        offset: previewOffset(),
      }),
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
      const graphActive = Boolean(
        status.data?.reportWindowsGraph && status.data?.windowsGraphAcknowledged,
      );

      toast.success(
        result.reported > 0
          ? graphActive
            ? "Compliance sent to Entra"
            : "Compliance transitions exported"
          : "No compliance changes to send",
        {
          description: graphActive
            ? `${result.evaluated} evaluated · ${result.changed} changed · ${result.reported} reported · ${result.failed} failed`
            : `${result.evaluated} evaluated · ${result.changed} changed · ${result.reported} exported · ${result.failed} failed. This is a signed webhook export; Apple and Android need Microsoft partner onboarding before Entra can gate access.`,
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
                    checked={value().windowsGraphAcknowledged}
                    disabled={!writable() || save.isPending}
                    onCheckedChange={(checked) =>
                      save.mutate({ windowsGraphAcknowledged: checked === true })
                    }
                    aria-label="Confirm the Azure app is approved for Windows compliance writes"
                  />
                  <span>
                    <span class="block font-medium text-foreground">
                      Approved Windows MDM app confirmed
                    </span>
                    <span class="block text-muted-foreground">
                      Microsoft only accepts isCompliant/isManaged writes from Intune or an
                      approved MDM app. Tick this only after the tenant's Azure app has that
                      approval; Graph writes stay off until it is ticked. Apple and Android never
                      use this path.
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
        title="Ordered compliance rules"
        description="Each enabled rule is evaluated against the device's inventory in this order. A failing rule becomes an ordered reason; a rule that does not apply to a platform is not-applicable, never compliant."
      >
        <Show
          when={status.data}
          fallback={
            <Show
              when={status.isError}
              fallback={<LoadingState label="Loading compliance rules…" size={16} />}
            >
              <ErrorText error={status.error} />
            </Show>
          }
        >
          {(value) => (
            <div class="grid gap-3">
              <For each={rules()}>
                {(rule, index) => (
                  <div class="rounded-lg border border-border p-3">
                    <div class="flex flex-wrap items-start justify-between gap-2">
                      <label class="flex items-start gap-2 text-xs">
                        <Checkbox
                          class="mt-0.5"
                          checked={rule.enabled}
                          disabled={!writable() || save.isPending}
                          onCheckedChange={(checked) =>
                            setRules(toggleEntraComplianceRule(rules(), rule.id, checked === true))
                          }
                          aria-label={`Enable the ${ENTRA_COMPLIANCE_RULE_LABELS[rule.id]} rule`}
                        />
                        <span>
                          <span class="block font-medium text-foreground">
                            {ENTRA_COMPLIANCE_RULE_LABELS[rule.id]}
                          </span>
                          <code class="block text-muted-foreground">{rule.id}</code>
                        </span>
                      </label>
                      <div class="flex items-center gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={!writable() || save.isPending || index() === 0}
                          onClick={() => setRules(moveEntraComplianceRule(rules(), index(), -1))}
                          aria-label={`Move ${ENTRA_COMPLIANCE_RULE_LABELS[rule.id]} up`}
                        >
                          Up
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={
                            !writable() || save.isPending || index() === rules().length - 1
                          }
                          onClick={() => setRules(moveEntraComplianceRule(rules(), index(), 1))}
                          aria-label={`Move ${ENTRA_COMPLIANCE_RULE_LABELS[rule.id]} down`}
                        >
                          Down
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={!writable() || save.isPending}
                          onClick={() => setRules(removeEntraComplianceRule(rules(), rule.id))}
                          aria-label={`Remove the ${ENTRA_COMPLIANCE_RULE_LABELS[rule.id]} rule`}
                        >
                          Remove
                        </Button>
                      </div>
                    </div>
                    <div class="mt-3 grid gap-3 sm:grid-cols-3">
                      <label class="grid gap-1 text-xs font-medium text-foreground">
                        Grace before a downgrade (minutes)
                        <Input
                          type="number"
                          min={0}
                          max={10080}
                          value={rule.graceMinutes}
                          disabled={!writable() || save.isPending}
                          onInput={(event) =>
                            setRules(
                              setEntraComplianceRuleGrace(
                                rules(),
                                rule.id,
                                Number(event.currentTarget.value),
                              ),
                            )
                          }
                        />
                      </label>
                      <Show when={entraComplianceRuleNeedsThreshold(rule.id)}>
                        <label class="grid gap-1 text-xs font-medium text-foreground">
                          Threshold ({entraComplianceRuleThresholdUnit(rule.id)})
                          <Input
                            type="number"
                            min={1}
                            value={rule.threshold ?? ""}
                            disabled={!writable() || save.isPending}
                            onInput={(event) =>
                              setRules(
                                setEntraComplianceRuleThreshold(
                                  rules(),
                                  rule.id,
                                  event.currentTarget.value === ""
                                    ? undefined
                                    : Number(event.currentTarget.value),
                                ),
                              )
                            }
                          />
                        </label>
                      </Show>
                      <Show when={rule.id === "requiredApp" || rule.id === "requiredProfile"}>
                        <label class="grid gap-1 text-xs font-medium text-foreground">
                          {rule.id === "requiredApp" ? "Bundle or package id" : "Configuration kind"}
                          <Input
                            value={rule.target ?? ""}
                            placeholder={
                              rule.id === "requiredApp"
                                ? "com.example.app"
                                : "mttx.apple.settings"
                            }
                            disabled={!writable() || save.isPending}
                            onInput={(event) =>
                              setRules(
                                setEntraComplianceRuleTarget(
                                  rules(),
                                  rule.id,
                                  event.currentTarget.value,
                                ),
                              )
                            }
                          />
                        </label>
                      </Show>
                    </div>
                  </div>
                )}
              </For>
              <Show when={value().rules.length === 0}>
                <p class="text-xs text-muted-foreground">
                  No rules are configured. Health mapping and platform gating still apply, but
                  every rule reason is absent.
                </p>
              </Show>
              <div class="flex flex-wrap items-center gap-2">
                <NativeSelect
                  class="w-auto"
                  value={newRuleId()}
                  disabled={!writable() || save.isPending}
                  onChange={(event) =>
                    setNewRuleId(event.currentTarget.value as EntraComplianceRuleId | "")
                  }
                  aria-label="Choose a compliance rule to add"
                >
                  <option value="">Add a rule…</option>
                  <For each={availableEntraComplianceRuleIds(rules())}>
                    {(id) => <option value={id}>{ENTRA_COMPLIANCE_RULE_LABELS[id]}</option>}
                  </For>
                </NativeSelect>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={!writable() || save.isPending || newRuleId() === ""}
                  onClick={() => {
                    const id = newRuleId();

                    if (!id) return;

                    setRules(addEntraComplianceRule(rules(), id));
                    setNewRuleId("");
                  }}
                >
                  Add
                </Button>
                <Button
                  size="sm"
                  pending={save.isPending}
                  disabled={!writable() || save.isPending}
                  onClick={() => save.mutate({ rules: rules() })}
                >
                  Save rules
                </Button>
                <span class="text-xs text-muted-foreground">
                  A zero rule grace inherits the tenant grace above.
                </span>
              </div>
              <ErrorText error={save.error} />
            </div>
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
                              <Show
                                when={device.reasons.length > 0}
                                fallback={<span>—</span>}
                              >
                                <details>
                                  <summary class="cursor-pointer select-none text-foreground">
                                    {device.reasons.length} reason
                                    {device.reasons.length === 1 ? "" : "s"}
                                  </summary>
                                  <ul class="mt-1 space-y-1">
                                    <For each={device.reasons}>
                                      {(reason) => (
                                        <li
                                          class={
                                            reason.severity === "error"
                                              ? "text-destructive"
                                              : reason.severity === "warning"
                                                ? "text-warning"
                                                : "text-muted-foreground"
                                          }
                                        >
                                          <span class="font-medium">{reason.code}</span>{" "}
                                          {reason.label}
                                          <span class="block text-xs opacity-80">
                                            {reason.source} · {reason.severity}
                                            {reason.graceUntil
                                              ? ` · grace until ${new Date(reason.graceUntil).toLocaleString()}`
                                              : ""}
                                          </span>
                                        </li>
                                      )}
                                    </For>
                                  </ul>
                                  <Show when={device.ruleStates.length > 0}>
                                    <p class="mt-1 text-xs opacity-80">
                                      Rules:{" "}
                                      {device.ruleStates
                                        .map((rule) => `${rule.id}=${rule.state}`)
                                        .join(", ")}
                                    </p>
                                  </Show>
                                </details>
                              </Show>
                            </td>
                            <td class="px-3 py-2 text-muted-foreground">{device.mapping.method}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
                <div class="mt-2 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                  <span>
                    Showing {value().devices.length === 0 ? 0 : previewOffset() + 1}–
                    {previewOffset() + value().devices.length}
                    {value().truncated ? "+" : ""}
                  </span>
                  <div class="flex items-center gap-1">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={previewOffset() === 0 || preview.isFetching}
                      onClick={() =>
                        setPreviewOffset((offset) => Math.max(0, offset - PREVIEW_PAGE_SIZE))
                      }
                    >
                      Previous
                    </Button>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={!value().truncated || preview.isFetching}
                      onClick={() => setPreviewOffset((offset) => offset + PREVIEW_PAGE_SIZE)}
                    >
                      Next
                    </Button>
                  </div>
                </div>
              </Show>
            </>
          )}
        </Show>
      </Panel>
    </div>
  );
}
