import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import {
  ENDPOINT_SECURITY_PROVIDER_KINDS,
  ENDPOINT_SECURITY_PROVIDER_LABELS,
  SECURITY_EVENT_ACTION_LABELS,
  SECURITY_EVENT_ACTIONS,
  SECURITY_EVENT_SEVERITIES,
  SECURITY_EVENT_SEVERITY_LABELS,
  SECURITY_LIMITS,
  SECURITY_POSTURE_LABELS,
  securityPlatformCapability,
} from "@mattrax/enterprise-domain/client";
import type {
  EndpointSecurityProviderKind,
  SecurityEventAction,
  SecurityEventSeverity,
} from "@mattrax/enterprise-domain/client";
import { Button } from "@mattrax/ui";
import { Checkbox, Input, NativeSelect } from "@mattrax/ui";
import { EmptyState, Field, Page, PageHeader, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import { errorMessage } from "~/lib/errors";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { useCan } from "~/lib/permissions";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { cn } from "~/lib/utils";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId } = args.params;

    return preloadPageWithPermissions(args, [
      {
        permission: "security.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.securityOverview(tenantId)),
      },
    ]);
  },
};

/** Read query data only after success so a pending query cannot suspend the page. */
function settledQueryData<T>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined {
  return query.isSuccess ? query.data : undefined;
}

const postureTone = (posture: string) =>
  posture === "protected"
    ? "text-success"
    : posture === "threat"
      ? "text-destructive"
      : "text-warning";

const severityTone = (severity: string) =>
  severity === "critical" || severity === "high"
    ? "text-destructive"
    : severity === "medium"
      ? "text-warning"
      : "text-muted-foreground";

export default function SecurityPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("security.write");
  const overview = useQuery(() => enterpriseQueries.securityOverview(params.tenantId));
  const data = () => settledQueryData(overview);

  const [severity, setSeverity] = createSignal<SecurityEventSeverity | "">("");
  const [action, setAction] = createSignal<SecurityEventAction | "">("");
  const [deviceId, setDeviceId] = createSignal("");
  const events = useQuery(() =>
    enterpriseQueries.securityEvents(params.tenantId, {
      severity: severity() || undefined,
      action: action() || undefined,
      deviceId: deviceId().trim() || undefined,
      limit: SECURITY_LIMITS.listLimitDefault,
    }),
  );
  const eventRows = () => settledQueryData(events)?.events ?? [];

  const [providerKind, setProviderKind] =
    createSignal<EndpointSecurityProviderKind>("jamf-protect");
  const [providerName, setProviderName] = createSignal("");
  const [providerCredential, setProviderCredential] = createSignal("");
  const [providerPollUrl, setProviderPollUrl] = createSignal("");
  const [ingestToken, setIngestToken] = createSignal<string | null>(null);
  const [formError, setFormError] = createSignal<unknown>();
  const [requireProtection, setRequireProtection] = createSignal(false);
  const [retentionDays, setRetentionDays] = createSignal(90);
  const [notificationEmails, setNotificationEmails] = createSignal("");
  const [settingsLoaded, setSettingsLoaded] = createSignal(false);

  const refresh = async () => {
    await qc.invalidateQueries({ queryKey: enterpriseKeys.securityOverview(params.tenantId) });
    await qc.invalidateQueries({ queryKey: enterpriseKeys.securityEvents(params.tenantId, {}) });
  };

  // Seed the form once from the query; user edits stay local until Save.
  const seedSettings = () => {
    const current = data()?.settings;

    if (!current || settingsLoaded()) return;

    setRequireProtection(current.requireEndpointProtection);
    setRetentionDays(current.retentionDays);
    setNotificationEmails(current.notificationEmails.join(", "));
    setSettingsLoaded(true);
  };

  const connectProvider = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.createSecurityProvider(params.tenantId, {
        kind: providerKind(),
        name: providerName().trim(),
        credential: providerCredential().trim() || undefined,
        pollUrl: providerPollUrl().trim() || undefined,
      }),
    onSuccess: async (result) => {
      setIngestToken(result.ingestToken ?? null);
      setProviderName("");
      setProviderCredential("");
      setProviderPollUrl("");
      setFormError(undefined);
      await refresh();
    },
    onError: (error) => setFormError(error),
  }));

  const saveSettings = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.patchSecuritySettings(params.tenantId, {
        requireEndpointProtection: requireProtection(),
        retentionDays: retentionDays(),
        notificationEmails: notificationEmails()
          .split(",")
          .map((email) => email.trim())
          .filter(Boolean),
      }),
    onSuccess: async () => {
      setFormError(undefined);
      await refresh();
    },
    onError: (error) => setFormError(error),
  }));

  const toggleProvider = useMutation(() => ({
    mutationFn: (input: { id: string; enabled: boolean }) =>
      enterprise.patchSecurityProvider(params.tenantId, input.id, { enabled: input.enabled }),
    onSuccess: refresh,
  }));

  const removeProvider = useMutation(() => ({
    mutationFn: (id: string) => enterprise.deleteSecurityProvider(params.tenantId, id),
    onSuccess: refresh,
  }));

  createEffect(() => data()?.settings, seedSettings);

  return (
    <Page wide>
      <PageHeader
        title="Endpoint security"
        description="Agent state, malware detections and the policy that decides whether a missing agent makes a device non-compliant."
      />

      <Show
        when={data()}
        fallback={
          <Show when={overview.isError} fallback={<Panel>Loading security state…</Panel>}>
            <QueryError error={overview.error} onRetry={() => void overview.refetch()} />
          </Show>
        }
      >
        {(overviewData) => (
          <div class="space-y-4">
            <div class="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
              <Panel>
                <p class="label-caps">Protected</p>
                <p class="mt-1 text-2xl font-semibold text-foreground">
                  {overviewData().counts.protected}
                </p>
                <p class="text-xs text-muted-foreground">
                  of {overviewData().counts.total} enrolled devices
                </p>
              </Panel>
              <Panel>
                <p class="label-caps">Unprotected</p>
                <p class="mt-1 text-2xl font-semibold text-warning">
                  {overviewData().counts.unprotected}
                </p>
                <p class="text-xs text-muted-foreground">
                  {overviewData().counts.notReporting} not reporting ·{" "}
                  {overviewData().counts.stopped} stopped · {overviewData().counts.missing} missing ·{" "}
                  {overviewData().counts.unverified} unverified
                </p>
              </Panel>
              <Panel>
                <p class="label-caps">Threats</p>
                <p class="mt-1 text-2xl font-semibold text-destructive">
                  {overviewData().counts.threat}
                </p>
                <p class="text-xs text-muted-foreground">
                  devices with a recent critical detection
                </p>
              </Panel>
              <Panel>
                <p class="label-caps">Critical detections</p>
                <p class="mt-1 text-2xl font-semibold text-foreground">
                  {overviewData().counts.criticalDetections}
                </p>
                <p class="text-xs text-muted-foreground">retained in this tenant</p>
              </Panel>
            </div>

            <Panel>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div>
                  <h2 class="text-sm font-semibold text-foreground">Protection policy</h2>
                  <p class="text-xs text-muted-foreground">
                    Missing evidence becomes a device health warning only when this tenant requires
                    endpoint protection. Detection history is capped by retention.
                  </p>
                </div>
              </div>
              <div class="mt-3 grid gap-3 sm:grid-cols-3">
                <label class="flex items-center gap-2 text-xs text-foreground">
                  <Checkbox
                    checked={requireProtection()}
                    disabled={!writable()}
                    onCheckedChange={(checked) => setRequireProtection(checked === true)}
                  />
                  Require endpoint protection
                </label>
                <Field label="Retention (days)">
                  <Input
                    type="number"
                    min={SECURITY_LIMITS.minRetentionDays}
                    max={SECURITY_LIMITS.maxRetentionDays}
                    value={retentionDays()}
                    disabled={!writable()}
                    onInput={(event) => setRetentionDays(Number(event.currentTarget.value))}
                  />
                </Field>
                <Field
                  label="Alert recipients"
                  hint="Comma-separated. Optional; webhooks always fire."
                >
                  <Input
                    value={notificationEmails()}
                    disabled={!writable()}
                    placeholder="security@example.com"
                    onInput={(event) => setNotificationEmails(event.currentTarget.value)}
                  />
                </Field>
              </div>
              <Show when={writable()}>
                <div class="mt-3 flex flex-wrap items-center gap-2">
                  <Button
                    size="sm"
                    disabled={saveSettings.isPending}
                    onClick={() => {
                      seedSettings();
                      saveSettings.mutate();
                    }}
                  >
                    {saveSettings.isPending ? "Saving…" : "Save policy"}
                  </Button>
                  <Show when={formError()}>
                    {(error) => (
                      <span class="text-xs text-destructive">{errorMessage(error())}</span>
                    )}
                  </Show>
                </div>
              </Show>
            </Panel>

            <Panel>
              <h2 class="text-sm font-semibold text-foreground">Security providers</h2>
              <p class="text-xs text-muted-foreground">
                Jamf Protect, Defender and SentinelOne post detections to a tenant-scoped webhook.
                Each provider token is shown once. The agent uses the device token already issued to
                mattraxd.
              </p>
              <Show
                when={overviewData().providers.length > 0}
                fallback={
                  <p class="mt-3 text-xs text-muted-foreground">No provider is connected.</p>
                }
              >
                <ul class="mt-3 divide-y divide-border rounded-lg border border-border">
                  <For each={overviewData().providers}>
                    {(provider) => (
                      <li class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                        <span class="min-w-0">
                          <span class="block font-medium text-foreground">{provider.name}</span>
                          <span class="block text-muted-foreground">
                            {ENDPOINT_SECURITY_PROVIDER_LABELS[provider.kind]} ·{" "}
                            {provider.status === "active"
                              ? "Reporting"
                              : provider.status === "warning"
                                ? "Not reporting"
                                : "Disabled"}
                            {provider.lastReportAt ? (
                              <>
                                {" "}
                                · last{" "}
                                <TimeHoverCard
                                  label="Provider last report"
                                  value={provider.lastReportAt}
                                  display="local"
                                  class="inline w-auto"
                                />
                              </>
                            ) : null}
                          </span>
                        </span>
                        <span class="flex flex-wrap items-center gap-2">
                          <Show when={provider.webhookConfigured}>
                            <span class="font-mono text-xs text-muted-foreground">
                              webhook …{provider.credentialSuffix ?? ""}
                            </span>
                          </Show>
                          <Show when={writable()}>
                            <Button
                              variant="outline"
                              size="sm"
                              disabled={toggleProvider.isPending}
                              onClick={() =>
                                toggleProvider.mutate({
                                  id: provider.id,
                                  enabled: provider.status === "disabled",
                                })
                              }
                            >
                              {provider.status === "disabled" ? "Enable" : "Disable"}
                            </Button>
                            <Button
                              variant="outline"
                              size="sm"
                              disabled={removeProvider.isPending}
                              onClick={() => {
                                if (window.confirm(`Remove ${provider.name}?`))
                                  removeProvider.mutate(provider.id);
                              }}
                            >
                              Remove
                            </Button>
                          </Show>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>

              <Show when={writable()}>
                <div class="mt-4 grid gap-3 border-t border-border pt-4 sm:grid-cols-2">
                  <Field label="Provider">
                    <NativeSelect
                      value={providerKind()}
                      onChange={(event) =>
                        setProviderKind(event.currentTarget.value as EndpointSecurityProviderKind)
                      }
                    >
                      <For each={ENDPOINT_SECURITY_PROVIDER_KINDS}>
                        {(kind) => (
                          <option value={kind}>{ENDPOINT_SECURITY_PROVIDER_LABELS[kind]}</option>
                        )}
                      </For>
                    </NativeSelect>
                  </Field>
                  <Field label="Name">
                    <Input
                      value={providerName()}
                      placeholder="Acme security"
                      onInput={(event) => setProviderName(event.currentTarget.value)}
                    />
                  </Field>
                  <Field label="API credential" hint="Sealed with the deployment secret; optional.">
                    <Input
                      type="password"
                      value={providerCredential()}
                      autocomplete="off"
                      onInput={(event) => setProviderCredential(event.currentTarget.value)}
                    />
                  </Field>
                  <Field label="Polling URL" hint="Optional HTTPS JSON fallback polled daily.">
                    <Input
                      value={providerPollUrl()}
                      placeholder="https://security.example.com/api/detections"
                      onInput={(event) => setProviderPollUrl(event.currentTarget.value)}
                    />
                  </Field>
                  <div class="sm:col-span-2">
                    <Button
                      size="sm"
                      disabled={connectProvider.isPending || providerName().trim() === ""}
                      onClick={() => {
                        setIngestToken(null);
                        connectProvider.mutate();
                      }}
                    >
                      {connectProvider.isPending ? "Connecting…" : "Connect provider"}
                    </Button>
                  </div>
                </div>
                <Show when={ingestToken()}>
                  {(token) => (
                    <div class="mt-3 rounded-lg bg-surface p-2.5 text-xs">
                      <p class="font-medium text-foreground">Webhook token (shown once)</p>
                      <p class="mt-1 break-all font-mono text-xs text-muted-foreground">
                        {token()}
                      </p>
                      <p class="mt-1 text-muted-foreground">
                        POST detections to <code>/api/v1/security-webhook/report</code> with this
                        value as the bearer token.
                      </p>
                    </div>
                  )}
                </Show>
              </Show>
            </Panel>

            <Panel>
              <div class="flex flex-wrap items-center justify-between gap-2">
                <h2 class="text-sm font-semibold text-foreground">Detections</h2>
                <div class="flex flex-wrap gap-2">
                  <NativeSelect
                    value={severity()}
                    onChange={(event) =>
                      setSeverity(event.currentTarget.value as SecurityEventSeverity | "")
                    }
                  >
                    <option value="">Every severity</option>
                    <For each={SECURITY_EVENT_SEVERITIES}>
                      {(value) => (
                        <option value={value}>{SECURITY_EVENT_SEVERITY_LABELS[value]}</option>
                      )}
                    </For>
                  </NativeSelect>
                  <NativeSelect
                    value={action()}
                    onChange={(event) =>
                      setAction(event.currentTarget.value as SecurityEventAction | "")
                    }
                  >
                    <option value="">Every action</option>
                    <For each={SECURITY_EVENT_ACTIONS}>
                      {(value) => (
                        <option value={value}>{SECURITY_EVENT_ACTION_LABELS[value]}</option>
                      )}
                    </For>
                  </NativeSelect>
                  <Input
                    class="w-48"
                    placeholder="Device ID"
                    value={deviceId()}
                    onInput={(event) => setDeviceId(event.currentTarget.value)}
                  />
                </div>
              </div>
              <Show
                when={eventRows().length > 0}
                fallback={
                  <EmptyState
                    title="No detections match"
                    description="Detections appear when a provider webhook or the signed agent reports one. Clear the filters to see everything retained."
                  />
                }
              >
                <ul class="mt-3 divide-y divide-border rounded-lg border border-border">
                  <For each={eventRows()}>
                    {(event) => (
                      <li class="px-3 py-2 text-xs">
                        <div class="flex flex-wrap items-center justify-between gap-2">
                          <a
                            href={`/t/${params.tenantId}/devices/${event.deviceId}`}
                            class="min-w-0 truncate font-medium text-foreground hover:underline"
                          >
                            {event.threatName}
                          </a>
                          <span class="flex items-center gap-2">
                            <span class={cn("font-medium", severityTone(event.severity))}>
                              {SECURITY_EVENT_SEVERITY_LABELS[event.severity]}
                            </span>
                            <span class="text-muted-foreground">
                              {SECURITY_EVENT_ACTION_LABELS[event.action]}
                            </span>
                          </span>
                        </div>
                        <p class="mt-1 flex flex-wrap items-center gap-2 text-muted-foreground">
                          <span>{event.deviceName}</span>
                          <TimeHoverCard
                            label="Detection"
                            value={event.occurredAt}
                            display="local"
                            class="inline w-auto"
                          />
                          <span>{ENDPOINT_SECURITY_PROVIDER_LABELS[event.providerKind]}</span>
                          <Show when={event.occurrenceCount > 1}>
                            <span>×{event.occurrenceCount}</span>
                          </Show>
                        </p>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
              <Show when={events.isError}>
                <QueryError error={events.error} onRetry={() => void events.refetch()} />
              </Show>
            </Panel>

            <Panel>
              <h2 class="text-sm font-semibold text-foreground">Unprotected devices</h2>
              <p class="text-xs text-muted-foreground">
                A device is protected only with fresh evidence that the agent is installed and
                running. Missing evidence is listed here; it is not treated as clean.
              </p>
              <Show
                when={overviewData().unprotectedDevices.length > 0}
                fallback={
                  <p class="mt-3 text-xs text-success">Every enrolled device is protected.</p>
                }
              >
                <ul class="mt-3 divide-y divide-border rounded-lg border border-border">
                  <For each={overviewData().unprotectedDevices}>
                    {(device) => (
                      <li class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                        <a
                          href={`/t/${params.tenantId}/devices/${device.id}`}
                          class="font-medium text-foreground hover:underline"
                        >
                          {device.name}
                        </a>
                        <span class="flex flex-wrap items-center gap-2">
                          <span class={postureTone(device.posture)}>
                            {SECURITY_POSTURE_LABELS[device.posture]}
                          </span>
                          <span class="text-muted-foreground">
                            <TimeHoverCard
                              label="Agent check-in"
                              value={device.lastCheckInAt}
                              display="local"
                              fallback="Never"
                              class="inline w-auto"
                            />
                          </span>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </Panel>

            <Panel>
              <h2 class="text-sm font-semibold text-foreground">What each platform can prove</h2>
              <dl class="mt-2 space-y-2 text-xs">
                <div>
                  <dt class="font-medium text-foreground">macOS</dt>
                  <dd class="text-muted-foreground">
                    {securityPlatformCapability("apple").detail}
                  </dd>
                </div>
                <div>
                  <dt class="font-medium text-foreground">Windows</dt>
                  <dd class="text-muted-foreground">{securityPlatformCapability("win").detail}</dd>
                </div>
                <div>
                  <dt class="font-medium text-foreground">Android</dt>
                  <dd class="text-muted-foreground">
                    {securityPlatformCapability("android").detail}
                  </dd>
                </div>
              </dl>
            </Panel>
          </div>
        )}
      </Show>
    </Page>
  );
}
