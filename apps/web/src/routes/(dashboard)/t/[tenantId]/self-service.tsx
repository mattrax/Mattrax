import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Badge, Button } from "@mattrax/ui";
import {
  EmptyState,
  Page,
  PageHeader,
  Panel,
  PageSkeleton,
  QueryError,
} from "~/components/mdm/common";
import { CommandIcon, Sparkles, MonitorSmartphone, ShieldCheck } from "~/components/ui/app-icons";
import { toast, toastFailure } from "~/components/toast";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type { SelfServiceApplication, SelfServiceScript } from "@mattrax/enterprise-domain/client";
import { preloadPage } from "~/lib/page-data";
import { AccessDenied, useCan } from "~/lib/permissions";
import { queryClient } from "~/lib/query-client";
import { cn } from "~/lib/utils";

export const route = {
  preload: ({ params, intent }: RoutePreloadFuncArgs) => {
    if (intent === "initial") return;

    return preloadPage([
      () => queryClient.ensureQueryData(enterpriseQueries.selfServicePortal(params.tenantId)),
    ]);
  },
};

const platformLabel = (proto: string) =>
  proto === "apple" ? "Apple" : proto === "win" ? "Windows" : "Android";

const statusLabel = (status: string) => {
  switch (status) {
    case "succeeded":
      return "Succeeded";
    case "failed":
      return "Failed";
    case "running":
      return "Running";
    case "queued":
    case "sent":
      return "Queued";
    default:
      return status;
  }
};

export default function SelfServicePage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const portal = useQuery(() => enterpriseQueries.selfServicePortal(params.tenantId));
  const [deviceId, setDeviceId] = createSignal("");

  const data = () => portal.data;
  const devices = () => data()?.devices ?? [];
  const selectedDevice = createMemo(() => {
    const chosen = devices().find((device) => device.id === deviceId());

    return chosen ?? devices().find((device) => device.status === "enrolled") ?? devices()[0];
  });
  const capability = createMemo(() =>
    data()?.capabilities.find((entry) => entry.proto === selectedDevice()?.proto),
  );

  const grouped = createMemo(() => {
    const groups = new Map<
      string,
      { applications: SelfServiceApplication[]; scripts: SelfServiceScript[] }
    >();

    for (const app of data()?.applications ?? []) {
      const group = groups.get(app.category) ?? { applications: [], scripts: [] };

      group.applications.push(app);
      groups.set(app.category, group);
    }

    for (const script of data()?.scripts ?? []) {
      const group = groups.get(script.category) ?? { applications: [], scripts: [] };

      group.scripts.push(script);
      groups.set(script.category, group);
    }

    return [...groups.entries()].sort(([left], [right]) => left.localeCompare(right));
  });

  const installedOnSelected = (app: SelfServiceApplication) =>
    selectedDevice() ? app.installedDeviceIds.includes(selectedDevice()!.id) : false;
  const pendingOnSelected = (app: SelfServiceApplication) =>
    selectedDevice() ? app.pendingDeviceIds.includes(selectedDevice()!.id) : false;

  const appEligible = (app: SelfServiceApplication) =>
    selectedDevice() ? app.eligibleDeviceIds.includes(selectedDevice()!.id) : false;

  const scriptEligible = (script: SelfServiceScript) =>
    selectedDevice() ? script.eligibleDeviceIds.includes(selectedDevice()!.id) : false;

  const install = useMutation(() => ({
    mutationFn: (input: { id: string; deviceId: string }) =>
      enterprise.installSelfServiceApplication(params.tenantId, input.id, input.deviceId),
    onSuccess: (result) => {
      toast.success(result.queued > 0 ? "Install queued" : "Nothing was queued", {
        description:
          result.message ??
          (result.queued > 0
            ? "Your device checks in shortly and Mattrax reports the result on its timeline."
            : "The item could not be delivered to this device right now."),
      });
    },
    onError: (error) =>
      toastFailure("Could not install this app", error, "Ask your administrator for help."),
    onSettled: () =>
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.selfServicePortal(params.tenantId),
      }),
  }));

  const run = useMutation(() => ({
    mutationFn: (input: { id: string; deviceId: string }) =>
      enterprise.runSelfServiceScript(params.tenantId, input.id, input.deviceId),
    onSuccess: (result) => {
      toast.success(result.queued > 0 ? "Action queued" : "Nothing was queued", {
        description:
          result.queued > 0
            ? "The result appears on your device timeline when it finishes."
            : "This device cannot run the action right now.",
      });
    },
    onError: (error) =>
      toastFailure("Could not run this action", error, "Ask your administrator for help."),
    onSettled: () =>
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.selfServicePortal(params.tenantId),
      }),
  }));

  return (
    <Show when={can("self_service.read")} fallback={<AccessDenied />}>
      <Page>
        <PageHeader
          title="Self Service"
          description="Install software your administrator has approved, and run the repair actions available for your devices."
          meta={
            <Show when={data()?.enabled}>
              <span class="tabular-nums">
                {(data()?.applications.length ?? 0) + (data()?.scripts.length ?? 0)} available
              </span>
              <span class="text-muted-foreground/40" aria-hidden="true">
                ·
              </span>
              <span class="tabular-nums">
                {devices().length} linked device{devices().length === 1 ? "" : "s"}
              </span>
            </Show>
          }
        />

        <Show when={!portal.isPending} fallback={<PageSkeleton rows={4} />}>
          <Show
            when={!portal.isError}
            fallback={<QueryError error={portal.error} onRetry={() => void portal.refetch()} />}
          >
            <Show
              when={data()?.enabled}
              fallback={
                <Panel>
                  <EmptyState
                    icon={Sparkles}
                    title="Self Service is not switched on"
                    description="Your administrator has not enabled the self-service portal for this organisation yet. Contact them if you need software installed."
                  />
                </Panel>
              }
            >
              <Show
                when={devices().length > 0}
                fallback={
                  <Panel>
                    <EmptyState
                      icon={MonitorSmartphone}
                      title="No devices linked to you"
                      description="Your Mattrax account is not linked to a managed device yet. Once your administrator links one, approved software and actions appear here."
                    />
                  </Panel>
                }
              >
                <Panel
                  title="Your device"
                  description="Actions below run only on the device you choose."
                >
                  <div class="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
                    <label class="flex min-w-0 flex-col gap-1 text-xs font-medium text-muted-foreground">
                      Apply actions to
                      <select
                        class="h-9 w-full rounded-lg border border-border bg-background px-2 text-sm text-foreground sm:w-72"
                        value={selectedDevice()?.id ?? ""}
                        onChange={(event) => setDeviceId(event.currentTarget.value)}
                      >
                        <For each={devices()}>
                          {(device) => (
                            <option value={device.id}>
                              {device.name} · {platformLabel(device.proto)}
                              {device.status === "enrolled" ? "" : " (not enrolled)"}
                            </option>
                          )}
                        </For>
                      </select>
                    </label>
                    <Show when={selectedDevice()}>
                      {(device) => (
                        <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                          <Badge variant={device().status === "enrolled" ? "success" : "outline"}>
                            {device().status}
                          </Badge>
                          <span>Last seen {new Date(device().lastSeenAt).toLocaleString()}</span>
                        </div>
                      )}
                    </Show>
                  </div>
                  <Show when={capability()?.note}>
                    {(note) => (
                      <p class="mt-3 rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                        {note()}
                      </p>
                    )}
                  </Show>
                </Panel>

                <Show
                  when={grouped().length > 0}
                  fallback={
                    <Panel>
                      <EmptyState
                        icon={ShieldCheck}
                        title="Nothing is available yet"
                        description="Your administrator has not published any approved software or actions for your devices. Check back later or ask them to add something."
                      />
                    </Panel>
                  }
                >
                  <For each={grouped()}>
                    {([category, group]) => (
                      <section class="flex flex-col gap-3">
                        <h2 class="text-sm font-semibold text-foreground">{category}</h2>
                        <div class="grid gap-3 md:grid-cols-2">
                          <For each={group.applications}>
                            {(app) => (
                              <article class="flex flex-col gap-3 rounded-xl border border-border bg-surface p-4">
                                <div class="flex items-start justify-between gap-3">
                                  <div class="min-w-0">
                                    <h3 class="truncate text-sm font-semibold text-foreground">
                                      {app.name}
                                    </h3>
                                    <p class="mt-1 line-clamp-3 text-xs leading-relaxed text-muted-foreground">
                                      {app.description || "Approved by your administrator."}
                                    </p>
                                  </div>
                                  <Badge variant="outline">{platformLabel(app.platform)}</Badge>
                                </div>
                                <div class="mt-auto flex flex-wrap items-center gap-2">
                                  <Show when={pendingOnSelected(app)}>
                                    <Badge variant="outline">Installation pending</Badge>
                                  </Show>
                                  <Show
                                    when={installedOnSelected(app)}
                                    fallback={
                                      <Button
                                        size="sm"
                                        disabled={!appEligible(app) || pendingOnSelected(app) || install.isPending}
                                        onClick={() =>
                                          install.mutate({
                                            id: app.id,
                                            deviceId: selectedDevice()!.id,
                                          })
                                        }
                                      >
                                        Install
                                      </Button>
                                    }
                                  >
                                    <Badge variant="success">Installed</Badge>
                                    <Button
                                      size="sm"
                                      variant="outline"
                                      disabled={!appEligible(app) || pendingOnSelected(app) || install.isPending}
                                      onClick={() =>
                                        install.mutate({
                                          id: app.id,
                                          deviceId: selectedDevice()!.id,
                                        })
                                      }
                                    >
                                      Reinstall
                                    </Button>
                                  </Show>
                                  <Show when={!appEligible(app) && app.unavailableReason}>
                                    {(reason) => (
                                      <span class="text-xs text-muted-foreground">{reason()}</span>
                                    )}
                                  </Show>
                                </div>
                              </article>
                            )}
                          </For>

                          <For each={group.scripts}>
                            {(script) => (
                              <article class="flex flex-col gap-3 rounded-xl border border-border bg-surface p-4">
                                <div class="flex items-start justify-between gap-3">
                                  <div class="min-w-0">
                                    <h3 class="truncate text-sm font-semibold text-foreground">
                                      {script.name}
                                    </h3>
                                    <p class="mt-1 line-clamp-3 text-xs leading-relaxed text-muted-foreground">
                                      {script.description || "An approved repair or setup action."}
                                    </p>
                                  </div>
                                  <CommandIcon class="size-4 shrink-0" />
                                </div>
                                <div class="mt-auto flex flex-wrap items-center gap-2">
                                  <Button
                                    size="sm"
                                    variant="outline"
                                    disabled={!scriptEligible(script) || run.isPending}
                                    onClick={() =>
                                      run.mutate({
                                        id: script.id,
                                        deviceId: selectedDevice()!.id,
                                      })
                                    }
                                  >
                                    Run
                                  </Button>
                                  <Show
                                    when={script.lastRuns.find(
                                      (entry) => entry.deviceId === selectedDevice()?.id,
                                    )}
                                  >
                                    {(last) => (
                                      <span
                                        class={cn(
                                          "text-xs",
                                          last().status === "failed"
                                            ? "text-destructive"
                                            : "text-muted-foreground",
                                        )}
                                      >
                                        Last run: {statusLabel(last().status)}
                                      </span>
                                    )}
                                  </Show>
                                  <Show when={!scriptEligible(script) && script.unavailableReason}>
                                    {(reason) => (
                                      <span class="text-xs text-muted-foreground">{reason()}</span>
                                    )}
                                  </Show>
                                </div>
                              </article>
                            )}
                          </For>
                        </div>
                      </section>
                    )}
                  </For>
                </Show>

                <Show when={(data()?.settings.links.length ?? 0) > 0}>
                  <Panel title="Help and links">
                    <ul class="flex flex-col gap-2">
                      <For each={data()?.settings.links ?? []}>
                        {(link) => (
                          <li>
                            <a
                              class="text-sm font-medium text-primary hover:underline"
                              href={link.url}
                              target="_blank"
                              rel="noopener noreferrer"
                            >
                              {link.label}
                            </a>
                            <Show when={link.description}>
                              <p class="text-xs text-muted-foreground">{link.description}</p>
                            </Show>
                          </li>
                        )}
                      </For>
                    </ul>
                  </Panel>
                </Show>

                <Show when={data()?.settings.supportUrl}>
                  {(support) => (
                    <p class="text-xs text-muted-foreground">
                      Need help?{" "}
                      <a class="text-primary hover:underline" href={support()}>
                        Contact your administrator
                      </a>
                      .
                    </p>
                  )}
                </Show>
              </Show>
            </Show>
          </Show>
        </Show>
      </Page>
    </Show>
  );
}
