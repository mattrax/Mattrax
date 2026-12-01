import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Badge, Button, Input, NativeSelect } from "@mattrax/ui";
import type {
  LicenceMetric,
  LicensedSoftwareInput,
  LicensedSoftwarePlatform,
} from "@mattrax/enterprise-domain/client";
import {
  softwareComplianceCsv,
  softwareComplianceSummaryText,
} from "@mattrax/enterprise-domain/client";
import {
  EmptyState,
  ErrorText,
  Field,
  Page,
  PageHeader,
  Panel,
  PlatformBadge,
  QueryError,
} from "~/components/mdm/common";
import ApplicationViewTabs from "~/components/mdm/application-view-tabs";
import TimeHoverCard from "~/components/time-hover-card";
import { toast } from "~/components/toast";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";

export const route = {
  preload: (args: RoutePreloadFuncArgs) =>
    preloadPageWithPermissions(args, [
      {
        permission: "applications.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.softwareCompliance(args.params.tenantId!)),
      },
    ]),
};

type LicenceDraft = {
  id: string | null;
  name: string;
  vendor: string;
  platform: LicensedSoftwarePlatform;
  identifier: string;
  licenseMetric: LicenceMetric;
  seatsOwned: string;
  renewalAt: string;
  annualCost: string;
  currency: string;
  notes: string;
};

const emptyDraft = (): LicenceDraft => ({
  id: null,
  name: "",
  vendor: "",
  platform: "apple",
  identifier: "",
  licenseMetric: "per-device",
  seatsOwned: "0",
  renewalAt: "",
  annualCost: "",
  currency: "USD",
  notes: "",
});

const draftFrom = (row: {
  id: string;
  name: string;
  vendor: string | null;
  platform: LicensedSoftwarePlatform;
  identifier: string | null;
  licenseMetric: LicenceMetric;
  seatsOwned: number;
  renewalAt: string | null;
  annualCostCents: number | null;
  currency: string | null;
  notes: string | null;
}): LicenceDraft => ({
  id: row.id,
  name: row.name,
  vendor: row.vendor ?? "",
  platform: row.platform,
  identifier: row.identifier ?? "",
  licenseMetric: row.licenseMetric,
  seatsOwned: String(row.seatsOwned),
  renewalAt: row.renewalAt ? row.renewalAt.slice(0, 10) : "",
  annualCost:
    row.annualCostCents === null ? "" : (row.annualCostCents / 100).toFixed(2),
  currency: row.currency ?? "USD",
  notes: row.notes ?? "",
});

const identifierHint = (platform: LicensedSoftwarePlatform) => {
  switch (platform) {
    case "win":
      return "MSI ProductCode, for example {4F3E…}. Leave blank to match the title name.";
    case "android":
      return "Android package name, for example com.example.app.";
    default:
      return "Bundle id, for example com.example.app. Leave blank to match the title name.";
  }
};

const statusVariant = (status: string): "success" | "warning" | "outline" | "info" =>
  status === "compliant"
    ? "success"
    : status === "over-allocated"
      ? "warning"
      : status === "unused"
        ? "info"
        : "outline";

const statusLabel = (status: string) =>
  status === "over-allocated"
    ? "Over-allocated"
    : status === "unused"
      ? "Unused"
      : status === "unknown"
        ? "Unknown"
        : "Compliant";

const money = (cents: number | null, currency: string | null) =>
  cents === null
    ? "—"
    : new Intl.NumberFormat(undefined, {
        style: "currency",
        currency: currency ?? "USD",
      }).format(cents / 100);

export default function SoftwareLicencesPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("applications.write");

  const report = useQuery(() => enterpriseQueries.softwareCompliance(params.tenantId));
  const [draft, setDraft] = createSignal<LicenceDraft | null>(null);

  const rows = createMemo(() => report.data?.licences ?? []);
  const applications = createMemo(() => report.data?.applications ?? []);

  const invalidate = () =>
    qc.invalidateQueries({ queryKey: enterpriseKeys.softwareCompliance(params.tenantId) });

  const save = useMutation(() => ({
    mutationFn: async (value: LicenceDraft) => {
      const payload: LicensedSoftwareInput = {
        name: value.name.trim(),
        vendor: value.vendor.trim() || null,
        platform: value.platform,
        identifier: value.identifier.trim() || null,
        licenseMetric: value.licenseMetric,
        seatsOwned: Math.max(0, Number.parseInt(value.seatsOwned || "0", 10) || 0),
        renewalAt: value.renewalAt ? new Date(`${value.renewalAt}T00:00:00.000Z`).toISOString() : null,
        annualCostCents: value.annualCost.trim()
          ? Math.round((Number.parseFloat(value.annualCost) || 0) * 100)
          : null,
        currency: value.currency.trim().toUpperCase() || null,
        notes: value.notes.trim() || null,
      };

      if (value.id)
        await enterprise.patchLicensedSoftware(params.tenantId, value.id, payload);
      else await enterprise.createLicensedSoftware(params.tenantId, payload);
    },
    onSuccess: async () => {
      toast.success("Licence saved");
      setDraft(null);
      await invalidate();
    },
  }));

  const remove = useMutation(() => ({
    mutationFn: (id: string) => enterprise.deleteLicensedSoftware(params.tenantId, id),
    onSuccess: async () => {
      toast.success("Licence deleted");
      await invalidate();
    },
  }));

  const exportCsv = () => {
    const data = report.data;
    if (!data) return;

    const blob = new Blob([softwareComplianceCsv(data)], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = `software-licences-${new Date().toISOString().slice(0, 10)}.csv`;
    anchor.click();
    URL.revokeObjectURL(url);
  };

  const update = (patch: Partial<LicenceDraft>) => {
    const current = draft() ?? emptyDraft();
    setDraft({ ...current, ...patch });
  };

  return (
    <Page>
      <PageHeader
        title="Usage & licences"
        description="Compare what is installed and used with the seats the organisation owns. Usage is aggregate foreground time from the endpoint agent; installed inventory comes from MDM."
        actions={
          <div class="flex items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={!report.data}
              onClick={exportCsv}
            >
              Export CSV
            </Button>
            <Show when={writable()}>
              <Button size="sm" onClick={() => setDraft(emptyDraft())}>
                New licence
              </Button>
            </Show>
          </div>
        }
      />
      <ApplicationViewTabs tenantId={params.tenantId ?? ""} active="licences" />

      <Show when={!writable()}>
        <ReadOnlyNotice>
          Your role can view usage and licences but not change licence records.
        </ReadOnlyNotice>
      </Show>

      <QueryError error={report.error} onRetry={() => void report.refetch()} />

      <Show when={report.data}>
        {(data) => (
          <>
            <Show when={data().totals.overAllocated + data().totals.unused > 0}>
              <div
                role="status"
                class="rounded-lg border border-warning/25 bg-warning/[0.07] px-4 py-3"
              >
                <p class="text-sm font-medium text-warning-foreground">
                  {softwareComplianceSummaryText(data())}
                </p>
                <p class="mt-0.5 text-xs text-muted-foreground">
                  A daily sweep records an audit event and sends webhooks for new issues, with a
                  cooldown so the same title is not repeated every day.
                </p>
              </div>
            </Show>

            <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
              <Panel title="Titles" description="Licence records in this tenant">
                <p class="p-4 text-2xl font-semibold tabular-nums">{data().totals.licences}</p>
              </Panel>
              <Panel title="Over-allocated" description="Installed devices exceed seats">
                <p class="p-4 text-2xl font-semibold tabular-nums text-warning-foreground">
                  {data().totals.overAllocated}
                </p>
              </Panel>
              <Panel title="Unused" description="No reported use in 90 days">
                <p class="p-4 text-2xl font-semibold tabular-nums">{data().totals.unused}</p>
              </Panel>
              <Panel title="Renewals due" description="Within the next 30 days">
                <p class="p-4 text-2xl font-semibold tabular-nums">
                  {data().totals.renewalsDue}
                </p>
              </Panel>
            </div>

            <Panel
              title="Usage reporting"
              description="What the platform actually reports, so an empty usage figure is never read as an unused application."
            >
              <div class="grid gap-3 p-4 sm:grid-cols-3">
                <For each={data().capabilities}>
                  {(capability) => (
                    <div class="rounded-lg border border-border p-3">
                      <div class="flex items-center gap-2">
                        <Badge variant={capability.reportsUsage ? "success" : "outline"}>
                          {capability.reportsUsage ? "Reports usage" : "Usage unavailable"}
                        </Badge>
                        <span class="text-xs font-medium">{capability.label}</span>
                      </div>
                      <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                        {capability.reason}
                      </p>
                    </div>
                  )}
                </For>
              </div>
              <div class="border-t border-border px-4 py-3 text-xs text-muted-foreground">
                <Show
                  when={data().usage.enabled}
                  fallback={
                    <p class="text-warning-foreground">
                      Usage reporting is disabled for this tenant. Installed inventory and licence
                      comparisons still work; usage figures are withheld.
                    </p>
                  }
                >
                  <p>
                    Retention: {data().usage.retentionDays} days · devices reporting in the last 90
                    days: {data().usage.devicesReporting} · last reported day:{" "}
                    {data().usage.lastReportedDay ?? "never"}
                  </p>
                </Show>
                <p class="mt-1">
                  Per-user and per-seat titles are compared with installed devices because Mattrax
                  has no entitled-user link. The CSV labels that basis as <code>device</code>.
                </p>
              </div>
            </Panel>

            <Show when={draft()}>
              {(value) => (
                <Panel
                  title={value().id ? "Edit licence" : "New licence"}
                  description="A title can be matched by an identifier or, when none is set, by its display name."
                >
                  <div class="grid gap-4 p-4 sm:grid-cols-2">
                    <Field label="Title">
                      <Input
                        value={value().name}
                        onInput={(event) => update({ name: event.currentTarget.value })}
                      />
                    </Field>
                    <Field label="Vendor">
                      <Input
                        value={value().vendor}
                        onInput={(event) => update({ vendor: event.currentTarget.value })}
                      />
                    </Field>
                    <Field label="Platform">
                      <NativeSelect
                        value={value().platform}
                        onChange={(event) =>
                          update({
                            platform: event.currentTarget.value as LicensedSoftwarePlatform,
                          })
                        }
                      >
                        <option value="apple">Apple</option>
                        <option value="win">Windows</option>
                        <option value="android">Android</option>
                      </NativeSelect>
                    </Field>
                    <Field label="Identifier" hint={identifierHint(value().platform)}>
                      <Input
                        value={value().identifier}
                        onInput={(event) => update({ identifier: event.currentTarget.value })}
                      />
                    </Field>
                    <Field label="Licence metric">
                      <NativeSelect
                        value={value().licenseMetric}
                        onChange={(event) =>
                          update({ licenseMetric: event.currentTarget.value as LicenceMetric })
                        }
                      >
                        <option value="per-device">Per device</option>
                        <option value="per-user">Per user</option>
                        <option value="per-seat">Per seat</option>
                      </NativeSelect>
                    </Field>
                    <Field label="Seats owned">
                      <Input
                        type="number"
                        min="0"
                        value={value().seatsOwned}
                        onInput={(event) => update({ seatsOwned: event.currentTarget.value })}
                      />
                    </Field>
                    <Field label="Renewal date">
                      <Input
                        type="date"
                        value={value().renewalAt}
                        onInput={(event) => update({ renewalAt: event.currentTarget.value })}
                      />
                    </Field>
                    <Field label="Annual cost" hint="Optional. Stored in minor units; shown in the selected currency.">
                      <div class="flex gap-2">
                        <Input
                          type="number"
                          min="0"
                          step="0.01"
                          value={value().annualCost}
                          onInput={(event) => update({ annualCost: event.currentTarget.value })}
                        />
                        <Input
                          class="w-20"
                          value={value().currency}
                          onInput={(event) => update({ currency: event.currentTarget.value })}
                        />
                      </div>
                    </Field>
                    <Field label="Notes">
                      <Input
                        value={value().notes}
                        onInput={(event) => update({ notes: event.currentTarget.value })}
                      />
                    </Field>
                  </div>
                  <div class="flex items-center gap-2 border-t border-border p-4">
                    <Button
                      size="sm"
                      disabled={save.isPending || !value().name.trim()}
                      onClick={() => save.mutate(value())}
                    >
                      {value().id ? "Save licence" : "Create licence"}
                    </Button>
                    <Button variant="outline" size="sm" onClick={() => setDraft(null)}>
                      Cancel
                    </Button>
                    <Show when={save.error}>
                      <ErrorText error={save.error} />
                    </Show>
                  </div>
                </Panel>
              )}
            </Show>

            <Panel
              title="Licence compliance"
              description="Seats owned compared with devices that have the title installed and devices that used it in the last 30/90 days."
            >
              <Show
                when={rows().length > 0}
                fallback={
                  <EmptyState
                    title="No licence records"
                    description="Add the titles the organisation owns to compare entitlement with installation and use."
                  />
                }
              >
                <div class="overflow-x-auto">
                  <table class="w-full text-left text-xs">
                    <thead class="border-b border-border text-muted-foreground">
                      <tr>
                        <th class="px-3 py-2 font-medium">Title</th>
                        <th class="px-3 py-2 font-medium">Platform</th>
                        <th class="px-3 py-2 text-right font-medium">Seats</th>
                        <th class="px-3 py-2 text-right font-medium">Installed</th>
                        <Show when={data().usage.enabled}>
                          <th class="px-3 py-2 text-right font-medium">Used 30d</th>
                          <th class="px-3 py-2 text-right font-medium">Used 90d</th>
                        </Show>
                        <th class="px-3 py-2 font-medium">Status</th>
                        <th class="px-3 py-2 font-medium">Renewal</th>
                        <th class="px-3 py-2 font-medium">Cost</th>
                        <th class="px-3 py-2 font-medium"></th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={rows()}>
                        {(row) => (
                          <tr class="border-b border-border/60 last:border-0">
                            <td class="px-3 py-2">
                              <p class="font-medium text-foreground">{row.name}</p>
                              <Show when={row.identifier}>
                                <p class="font-mono text-xs text-muted-foreground">
                                  {row.identifier}
                                </p>
                              </Show>
                            </td>
                            <td class="px-3 py-2">
                              <PlatformBadge proto={row.platform} />
                            </td>
                            <td class="px-3 py-2 text-right tabular-nums">{row.seatsOwned}</td>
                            <td class="px-3 py-2 text-right tabular-nums">
                              {row.installedDevices}
                              <Show when={row.overBy > 0}>
                                <span class="ml-1 text-warning-foreground">+{row.overBy}</span>
                              </Show>
                            </td>
                            <Show when={data().usage.enabled}>
                              <td class="px-3 py-2 text-right tabular-nums">
                                <Show when={row.usageReported} fallback="—">
                                  {row.usedLast30Days}
                                </Show>
                              </td>
                              <td class="px-3 py-2 text-right tabular-nums">
                                <Show when={row.usageReported} fallback="—">
                                  {row.usedLast90Days}
                                </Show>
                              </td>
                            </Show>
                            <td class="px-3 py-2">
                              <Badge variant={statusVariant(row.status)}>{statusLabel(row.status)}</Badge>
                            </td>
                            <td class="px-3 py-2">
                              <Show when={row.renewalAt} fallback={"—"}>
                                {(renewal) => (
                                  <span class={row.renewalDue ? "text-warning-foreground" : ""}>
                                    <TimeHoverCard label="Renewal" value={renewal()} display="local" />
                                  </span>
                                )}
                              </Show>
                            </td>
                            <td class="px-3 py-2 tabular-nums">
                              {money(row.annualCostCents, row.currency)}
                            </td>
                            <td class="px-3 py-2">
                              <Show when={writable()}>
                                <div class="flex items-center gap-1">
                                  <Button
                                    variant="outline"
                                    size="sm"
                                    onClick={() => setDraft(draftFrom(row))}
                                  >
                                    Edit
                                  </Button>
                                  <Button
                                    variant="outline"
                                    size="sm"
                                    disabled={remove.isPending}
                                    onClick={() => {
                                      if (window.confirm(`Delete the licence record for ${row.name}?`))
                                        remove.mutate(row.id);
                                    }}
                                  >
                                    Delete
                                  </Button>
                                </div>
                              </Show>
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              </Show>
              <Show when={remove.error}>
                <div class="px-4 pb-3">
                  <ErrorText error={remove.error} />
                </div>
              </Show>
            </Panel>

            <Panel
              title="Applications"
              description="Every installed application and, where the platform reports it, its usage. Unlicensed titles are included."
            >
              <Show
                when={applications().length > 0}
                fallback={<EmptyState title="No application inventory" description="Applications appear after a device reports inventory." />}
              >
                <div class="overflow-x-auto">
                  <table class="w-full text-left text-xs">
                    <thead class="border-b border-border text-muted-foreground">
                      <tr>
                        <th class="px-3 py-2 font-medium">Application</th>
                        <th class="px-3 py-2 font-medium">Platform</th>
                        <th class="px-3 py-2 text-right font-medium">Installed</th>
                        <Show when={data().usage.enabled}>
                          <th class="px-3 py-2 text-right font-medium">Used 30d</th>
                          <th class="px-3 py-2 text-right font-medium">Used 90d</th>
                        </Show>
                        <th class="px-3 py-2 font-medium">Last used</th>
                        <th class="px-3 py-2 font-medium">Licence</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={applications()}>
                        {(row) => (
                          <tr class="border-b border-border/60 last:border-0">
                            <td class="px-3 py-2">
                              <p class="font-medium text-foreground">
                                {row.name ?? row.applicationId}
                              </p>
                              <p class="font-mono text-xs text-muted-foreground">
                                {row.applicationId}
                              </p>
                            </td>
                            <td class="px-3 py-2">
                              <Show when={row.platform} fallback={"—"}>
                                {(platform) => <PlatformBadge proto={platform()} />}
                              </Show>
                            </td>
                            <td class="px-3 py-2 text-right tabular-nums">{row.installedDevices}</td>
                            <Show when={data().usage.enabled}>
                              <td class="px-3 py-2 text-right tabular-nums">
                                <Show when={row.usageReported} fallback={"—"}>
                                  {row.usedLast30Days}
                                </Show>
                              </td>
                              <td class="px-3 py-2 text-right tabular-nums">
                                <Show when={row.usageReported} fallback={"—"}>
                                  {row.usedLast90Days}
                                </Show>
                              </td>
                            </Show>
                            <td class="px-3 py-2">{row.lastUsedAt ?? "—"}</td>
                            <td class="px-3 py-2">
                              <Show when={row.licence} fallback={<Badge variant="outline">Unlicensed</Badge>}>
                                {(licence) => (
                                  <Badge variant={statusVariant(licence().status)}>
                                    {licence().name}
                                  </Badge>
                                )}
                              </Show>
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              </Show>
            </Panel>
          </>
        )}
      </Show>
    </Page>
  );
}
