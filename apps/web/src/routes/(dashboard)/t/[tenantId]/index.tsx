import { WidgetId } from "@mattrax/crypto";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useTenantParam } from "~/lib/route-params";
import { useNavigate } from "~/lib/navigation";
import { Option, Schema } from "effect";
import { useMutation, useQuery } from "@tanstack/solid-query";
import { createMemo, For, Match, Show, Switch } from "solid-js";
import { defaultOverviewWidgets } from "@mattrax/enterprise-domain/client";
import type {
  DashboardQueryBatchResponse,
  DashboardWidget,
  TenantOverviewResponse,
} from "@mattrax/enterprise-domain/client";
import {
  EmptyState as UIEmptyState,
  Page,
  PageActions,
  PageDescription,
  PageHeader,
  PageHeaderBody,
  PageTitle,
  Skeleton,
} from "@mattrax/ui";
import { ErrorText, QueryError } from "~/components/mdm/common";
import MigrationBanner from "~/components/migration-banner";
import MissingDevicesBanner from "~/components/missing-devices-banner";
import OnboardingChecklist from "~/components/onboarding-checklist";
import SoftwareUpdatesBanner from "~/components/software-updates-banner";
import OsComplianceSummary from "~/components/os-compliance-summary";
import {
  DashboardWidgetBatchProvider,
  DashboardWidgetView,
  dashboardWidgetTypeLabel,
  useDashboardWidgetBatch,
} from "~/components/dashboard/widget";
import { OverviewHealthProvider } from "~/components/dashboard/overview-health";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { Star } from "~/components/ui/app-icons";
import { cn } from "~/lib/utils";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { overviewState } from "~/components/dashboard/overview-state";
import { useCan } from "~/lib/permissions";
import { routes } from "~/lib/routes";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { ONBOARDING_WRITE_PERMISSIONS } from "~/lib/onboarding-query";
import { queryClient } from "~/lib/query-client";

/** Preview widgets share the built-in layout, but stat, chart, table and note
 * rows are capped so an empty fleet never leaves a page-tall blank surface. */
function previewHeight(type: string): number | undefined {
  if (type === "stat") return 2;

  if (type === "pie" || type === "bar" || type === "table") return 4;

  if (type === "markdown") return 2;

  return undefined;
}

/**
 * Preview ids are minted on first render, not at module load: Workers forbid
 * `crypto.randomUUID()` in the global scope, and a module-level call crashes
 * the isolate before any request can be served.
 */
let previewWidgetIds: ReadonlyArray<ReturnType<typeof WidgetId.make>> | undefined;
const getPreviewWidgetIds = (): ReadonlyArray<ReturnType<typeof WidgetId.make>> =>
  (previewWidgetIds ??= defaultOverviewWidgets().map(() => WidgetId.make()));

const previewWidgets = (): DashboardWidget[] => {
  const previewIds = getPreviewWidgetIds();

  const widgets = defaultOverviewWidgets().map((widget, index) => ({
    id: previewIds[index]!,
    type: widget.type,
    title: widget.title,
    config: widget.config,
    x: widget.x,
    y: widget.y,
    w: widget.w,
    h: Math.min(widget.h, previewHeight(widget.type) ?? widget.h),
    createdAt: new Date(0).toISOString(),
    updatedAt: new Date(0).toISOString(),
  }));

  // Capping a row's height leaves a hole unless the rows below move up. Walk
  // the original bands in order and re-stack them at their capped heights.
  const bands = [...new Set(widgets.map((widget) => widget.y))].sort((a, b) => a - b);
  let cursor = 0;

  for (const band of bands) {
    const rows = widgets.filter((widget) => widget.y === band);

    for (const widget of rows) widget.y = cursor;
    cursor += Math.max(...rows.map((widget) => widget.h));
  }

  return widgets;
};

/** A quiet monochrome ramp for widget charts, scoped to the overview. The
 * design system intentionally leaves the chart slots to the page. */
const chartRamp = {
  "--chart-accent": "var(--foreground)",
  "--chart-accent-ink": "var(--foreground)",
  "--chart-1": "var(--foreground)",
  "--chart-2": "var(--muted-foreground)",
  "--chart-3": "var(--subtle-foreground)",
  "--chart-4": "var(--border-strong)",
  "--chart-5": "var(--border)",
  "--chart-6": "var(--muted-foreground)",
  "--chart-7": "var(--subtle-foreground)",
  "--chart-8": "var(--border-strong)",
  "--chart-9": "var(--border)",
  "--chart-positive": "var(--foreground)",
  "--chart-caution": "var(--muted-foreground)",
  "--chart-negative": "var(--border-strong)",
  "--chart-muted": "var(--border)",
};

function WidgetGrid(props: {
  widgets: ReadonlyArray<DashboardWidget>;
  tenantId: string;
  /** Widget results the overview response already carries. */
  initialData?: DashboardQueryBatchResponse;
  initialDataUpdatedAt?: number;
}) {
  return (
    <DashboardWidgetBatchProvider
      widgets={props.widgets}
      tenantId={props.tenantId}
      initialData={props.initialData}
      initialDataUpdatedAt={props.initialDataUpdatedAt}
    >
      <div class="dashboard-grid" style={chartRamp}>
        <For each={props.widgets}>
          {(widget) => {
            const batchFor = useDashboardWidgetBatch();

            return (
              <article
                class={cn(
                  "dashboard-widget col-start-(--widget-col-start) col-end-(--widget-col-end) row-start-(--widget-row-start) row-end-(--widget-row-end) flex min-h-0 flex-col overflow-hidden rounded-xl border border-border bg-card p-3.5 shadow-card",
                  `dashboard-widget-${widget.type}`,
                  // Stat widgets are rendered by the shared widget view; on the
                  // overview they follow the design system's compact metric scale.
                  widget.type === "stat" &&
                    "[&_p.tabular-nums]:text-lg [&_p.tabular-nums]:font-semibold [&_p.tabular-nums]:tracking-tight",
                )}
                style={{
                  "--widget-col-start": widget.x + 1,
                  "--widget-col-end": widget.x + widget.w + 1,
                  "--widget-row-start": widget.y + 1,
                  "--widget-row-end": widget.y + widget.h + 1,
                }}
              >
                <header class="px-0.5 pb-2">
                  <h2 class="truncate text-xs font-medium text-foreground">{widget.title}</h2>
                  <Show when={widget.type !== "stat"}>
                    <p class="truncate text-xs capitalize text-subtle-foreground">
                      {widget.type === "markdown"
                        ? "Markdown"
                        : `${dashboardWidgetTypeLabel(widget.type)} · ${String(
                            Option.getOrUndefined(
                              Schema.decodeUnknownOption(
                                Schema.Struct({ dataset: Schema.optional(Schema.Json) }),
                              )(widget.config),
                            )?.dataset ?? "devices",
                          )}`}
                    </p>
                  </Show>
                </header>
                <div class="min-h-0 flex-1 overflow-hidden">
                  <DashboardWidgetView
                    widget={widget}
                    tenantId={props.tenantId}
                    batch={batchFor?.(widget)}
                  />
                </div>
              </article>
            );
          }}
        </For>
      </div>
    </DashboardWidgetBatchProvider>
  );
}

function OverviewHeader(props: {
  name: string;
  description?: string | null;
  isDefault?: boolean;
  preview?: boolean;
  dashboardId?: string;
  tenantId: string;
  create: () => void;
  creating: boolean;
  error?: unknown;
}) {
  const { can } = useCan();

  return (
    <>
      <PageHeader>
        <PageHeaderBody>
          <div class="label-caps mb-1.5">Overview</div>
          <div class="flex flex-wrap items-center gap-2">
            <PageTitle>{props.name}</PageTitle>
            <Show when={props.isDefault}>
              <Badge variant="secondary">
                <Star class="size-3" />
                Default
              </Badge>
            </Show>
            <Show when={props.preview}>
              <Badge variant="outline">Built-in preview</Badge>
            </Show>
          </div>
          <PageDescription class="mt-1 max-w-2xl">
            {props.description?.trim() ||
              "Shared live views of your fleet. Create a dashboard to make this page your own."}
          </PageDescription>
        </PageHeaderBody>
        <PageActions>
          <Show when={props.dashboardId}>
            {(id) => (
              <Button
                as="a"
                href={routes.tenant(props.tenantId).dashboard(id())}
                size="sm"
                variant="outline"
              >
                Open dashboard
              </Button>
            )}
          </Show>
          <Button
            as="a"
            href={routes.tenant(props.tenantId).dashboards()}
            size="sm"
            variant="ghost"
          >
            All dashboards
          </Button>
          <Show when={can("dashboards.write")}>
            <Button size="sm" disabled={props.creating} onClick={props.create}>
              {props.creating
                ? "Creating…"
                : props.preview
                  ? "Customise overview"
                  : "New dashboard"}
            </Button>
          </Show>
        </PageActions>
      </PageHeader>
      <Show when={props.error}>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <ErrorText error={props.error} />
          <Show when={can("dashboards.write")}>
            <Button
              size="xs"
              variant="outline"
              disabled={props.creating}
              onClick={() => props.create()}
            >
              Try again
            </Button>
          </Show>
        </div>
      </Show>
    </>
  );
}

function OverviewBanners(props: { tenantId: string }) {
  return (
    <>
      <MigrationBanner tenantId={props.tenantId} />
      <MissingDevicesBanner tenantId={props.tenantId} />
      <SoftwareUpdatesBanner tenantId={props.tenantId} />
      <OnboardingChecklist tenantId={props.tenantId} />
      <OsComplianceSummary tenantId={props.tenantId} />
    </>
  );
}

function LoadedOverview(props: {
  tenantId: string;
  overview: TenantOverviewResponse;
  /** When the overview response was fetched, used to age its widget seed. */
  dataUpdatedAt?: number;
  create: () => void;
  creating: boolean;
  error?: unknown;
}) {
  const dashboard = () => props.overview.dashboard!;
  const { can } = useCan();

  return (
    <OverviewHealthProvider health={props.overview.health}>
      <Page class="dashboard-reveal gap-5">
        <OverviewHeader
          name={dashboard().name}
          description={dashboard().description}
          isDefault={dashboard().isDefault}
          dashboardId={dashboard().id}
          tenantId={props.tenantId}
          create={props.create}
          creating={props.creating}
          error={props.error}
        />
        <OverviewBanners tenantId={props.tenantId} />
        <Show
          when={dashboard().widgets.length > 0}
          fallback={
            <UIEmptyState
              class="my-10"
              title="This dashboard is empty"
              description="Add widgets from the dashboard editor to share tables, charts and notes."
              action={
                <Show when={can("dashboards.write")}>
                  <Button
                    as="a"
                    href={routes.tenant(props.tenantId).dashboard(dashboard().id, { edit: "1" })}
                    size="sm"
                  >
                    Edit dashboard
                  </Button>
                </Show>
              }
            />
          }
        >
          <WidgetGrid
            widgets={dashboard().widgets}
            tenantId={props.tenantId}
            initialData={props.overview.widgets}
            initialDataUpdatedAt={props.dataUpdatedAt}
          />
        </Show>
      </Page>
    </OverviewHealthProvider>
  );
}

function PreviewOverview(props: {
  tenantId: string;
  overview: TenantOverviewResponse;
  dataUpdatedAt?: number;
  create: () => void;
  creating: boolean;
  error?: unknown;
}) {
  const widgets = createMemo(previewWidgets);
  const { can } = useCan();

  return (
    <OverviewHealthProvider health={props.overview.health}>
      <Page class="dashboard-reveal gap-5">
        <OverviewHeader
          name="Fleet overview"
          preview
          tenantId={props.tenantId}
          create={props.create}
          creating={props.creating}
          error={props.error}
        />
        <OverviewBanners tenantId={props.tenantId} />
        <WidgetGrid
          widgets={widgets()}
          tenantId={props.tenantId}
          initialData={props.overview.widgets}
          initialDataUpdatedAt={props.dataUpdatedAt}
        />
        <div class="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-dashed border-border-strong bg-card px-3.5 py-3">
          <p class="text-xs text-muted-foreground">
            This is the built-in overview. Create a dashboard to add widgets, write team notes and
            share a layout with everyone.
          </p>
          <Show when={can("dashboards.write")}>
            <Button size="sm" disabled={props.creating} onClick={props.create}>
              {props.creating ? "Creating…" : "Create from this layout"}
            </Button>
          </Show>
        </div>
      </Page>
    </OverviewHealthProvider>
  );
}

/** The cold-load shell: the overview's shape with none of its content or actions. */
function OverviewSkeleton() {
  return (
    <Page aria-busy="true">
      <p role="status" class="sr-only">
        Loading overview
      </p>
      <PageHeader>
        <PageHeaderBody>
          <Skeleton class="mb-2 h-2.5 w-16" />
          <Skeleton class="h-6 w-52" />
          <Skeleton class="mt-2 h-3 w-full max-w-xl" />
        </PageHeaderBody>
      </PageHeader>
      <div class="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <For each={[0, 1, 2, 3]}>{() => <Skeleton class="h-24 rounded-xl" />}</For>
      </div>
      <div class="grid gap-3 xl:grid-cols-3">
        <Skeleton class="h-56 rounded-xl xl:col-span-2" />
        <Skeleton class="h-56 rounded-xl" />
      </div>
      <Skeleton class="h-48 rounded-xl" />
    </Page>
  );
}

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const tenantId = args.params.tenantId;

    if (!tenantId) return;

    return preloadPageWithPermissions(args, [
      {
        permission: "dashboards.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.overview(tenantId)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.osFleet(tenantId)),
      },
      {
        anyPermission: ONBOARDING_WRITE_PERMISSIONS,
        load: () => queryClient.ensureQueryData(enterpriseQueries.onboarding(tenantId)),
      },
    ]);
  },
};

export default function TenantOverviewPage() {
  const tenant = useTenantParam();
  const navigate = useNavigate();
  const tenantId = () => tenant()!;
  const overview = useQuery(() => enterpriseQueries.overview(tenantId()));

  const create = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.createDashboard(tenantId(), { name: "Overview", template: "overview" }),
    onSuccess: (result) => {
      // The destination page refreshes the overview and dashboard list once it
      // has landed: invalidating them from this action holds the router's
      // transition open, so the destination renders once and then never updates.
      navigate(routes.tenant(tenantId()).dashboard(result.id, { edit: "1" }), {
        state: { refreshDashboardCaches: true },
      });
    },
  }));

  const state = () => overviewState(overview);

  return (
    <Switch>
      <Match when={state() === "pending"}>
        <OverviewSkeleton />
      </Match>
      <Match when={state() === "error"}>
        <Page>
          <QueryError error={overview.error} onRetry={() => void overview.refetch()} />
        </Page>
      </Match>
      <Match when={state() === "empty"}>
        <Show when={overview.data}>
          {(data) => (
            <PreviewOverview
              tenantId={tenantId()}
              overview={data()}
              dataUpdatedAt={overview.dataUpdatedAt}
              create={() => create.mutate()}
              creating={create.isPending}
              error={create.error}
            />
          )}
        </Show>
      </Match>
      <Match when={state() === "ready"}>
        <Show when={overview.data}>
          {(data) => (
            <LoadedOverview
              tenantId={tenantId()}
              overview={data()}
              dataUpdatedAt={overview.dataUpdatedAt}
              create={() => create.mutate()}
              creating={create.isPending}
              error={create.error}
            />
          )}
        </Show>
      </Match>
    </Switch>
  );
}
