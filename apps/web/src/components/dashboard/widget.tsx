import { settledQueryData } from "~/lib/settled-query-data";
import { useQueries, useQuery } from "@tanstack/solid-query";
import type {
  DashboardQueryBatchResponse,
  DashboardQueryRequest,
  DashboardQueryResponse,
  DashboardQueryRow,
  DashboardWidget,
  DashboardWidgetConfig,
} from "@mattrax/enterprise-domain/client";
import {
  DashboardMarkdownConfig,
  DashboardWidgetConfig as DashboardWidgetConfigSchema,
} from "@mattrax/enterprise-domain/client";
import { Match, Option, Schema } from "effect";
import {
  For,
  Show,
  createContext,
  createMemo,
  createSignal,
  onCleanup,
  onSettled,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { isServer } from "@solidjs/web";
import { TABLE_HEADER_HEIGHT, getTableRenderWindow } from "~/components/mdm/table-render-window";
import TimeHoverCard from "~/components/time-hover-card";
import Markdown from "~/components/dashboard/markdown";
import { useEnterprise } from "~/lib/enterprise/context";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { cn } from "~/lib/utils";
import { errorPresentation, raisedFailure } from "~/lib/errors";
import { Button } from "@mattrax/ui";

const CHART_COLORS = [
  "var(--chart-1)",
  "var(--chart-3)",
  "var(--chart-4)",
  "var(--chart-5)",
  "var(--chart-2)",
  "var(--violet-9)",
  "var(--blue-11)",
  "var(--green-11)",
];

/**
 * Widget config is decoded with the domain schema, so the fields the browser
 * reads are the fields the backend wrote.
 */
const decodeQueryConfig = Schema.decodeUnknownOption(DashboardWidgetConfigSchema);

const decodeMarkdownConfig = Schema.decodeUnknownOption(DashboardMarkdownConfig);

const isString = Schema.is(Schema.String);

const isNumber = Schema.is(Schema.Number);

const isBoolean = Schema.is(Schema.Boolean);

const isWeakKey = (value: unknown): value is object =>
  (typeof value === "object" && value !== null) || typeof value === "function";

/**
 * Widget config is immutable JSON: a new version arrives as a new object.
 * Cache the decoded value so the batch provider and widget view can share it.
 */
/** Read query data only after success so pending async values never suspend during render. */
export const createDashboardWidgetConfigResolver = (
  decode: (config: unknown) => Option.Option<DashboardWidgetConfig>,
) => {
  const cache = new WeakMap<object, DashboardWidgetConfig>();

  return (config: unknown): DashboardWidgetConfig => {
    if (isWeakKey(config)) {
      const cached = cache.get(config);

      if (cached !== undefined) return cached;
    }

    const resolved = Option.getOrUndefined(decode(config)) ?? {};

    if (isWeakKey(config)) cache.set(config, resolved);

    return resolved;
  };
};

const resolveQueryConfig = createDashboardWidgetConfigResolver(decodeQueryConfig);

const queryRequestForConfig = (
  widget: Pick<DashboardWidget, "type">,
  config: DashboardWidgetConfig,
): DashboardQueryRequest => ({
  dataset: config.dataset ?? "devices",
  query: config.query ?? { all: [] },
  userFilter: config.userFilter,
  ...(config.licenceStatus ? { licenceStatus: config.licenceStatus } : {}),
  groupBy: config.dimension,
  limit: config.limit,
  countOnly: widget.type === "stat",
});

const markdownOf = (widget: DashboardWidget): string =>
  Option.getOrUndefined(decodeMarkdownConfig(widget.config))?.markdown ?? "";

const DEVICE_COLUMNS = new Map([
  ["name", "Name"],
  ["platform", "Platform"],
  ["osVersion", "OS"],
  ["status", "Status"],
  ["health", "Health"],
  ["lastSeenAt", "Last seen"],
  ["enrolledAt", "Enrolled"],
  ["model", "Model"],
  ["serial", "Serial"],
]);

const SOFTWARE_COLUMNS = new Map([
  ["name", "Application"],
  ["version", "Version"],
  ["managed", "Managed"],
  ["deviceCount", "Devices"],
  ["bundleId", "Bundle ID"],
]);

const PATCH_COLUMNS = new Map([
  ["name", "Application"],
  ["status", "Patch state"],
  ["version", "Target version"],
  ["deviceCount", "Devices"],
  ["bundleId", "Bundle ID"],
]);

const USER_COLUMNS = new Map([
  ["name", "Name"],
  ["email", "Email"],
  ["status", "Status"],
  ["source", "Source"],
]);

const USAGE_COLUMNS = new Map([
  ["name", "Application"],
  ["platform", "Platform"],
  ["usageSeconds", "Usage (30d)"],
  ["usedLast30Days", "Used 30d"],
  ["usedLast90Days", "Used 90d"],
  ["lastUsedAt", "Last used"],
  ["licenceStatus", "Licence status"],
  ["seatsOwned", "Seats"],
  ["seatsAvailable", "Seats free"],
  ["deviceCount", "Installed"],
  ["renewalAt", "Renewal"],
  ["bundleId", "Bundle ID"],
]);

const columnsFor = (dataset: string | undefined) => {
  if (dataset === "software") return SOFTWARE_COLUMNS;

  if (dataset === "users") return USER_COLUMNS;

  if (dataset === "patch") return PATCH_COLUMNS;

  if (dataset === "usage") return USAGE_COLUMNS;

  return DEVICE_COLUMNS;
};

const defaultColumns = (dataset: string | undefined) => {
  if (dataset === "software") return ["name", "version", "managed", "deviceCount"];

  if (dataset === "users") return ["name", "email", "status", "source"];

  if (dataset === "patch") return ["name", "status", "version", "deviceCount"];

  if (dataset === "usage")
    return ["name", "usageSeconds", "usedLast30Days", "licenceStatus", "seatsOwned", "deviceCount"];

  return ["name", "platform", "osVersion", "status", "health", "lastSeenAt"];
};

const datasetNoun = (dataset: string | undefined) =>
  Match.value(dataset).pipe(
    Match.when("software", () => "applications"),
    Match.when("users", () => "users"),
    Match.when("patch", () => "patch states"),
    Match.when("usage", () => "applications"),
    Match.orElse(() => "devices"),
  );

const datasetCaption = (dataset: string | undefined) =>
  Match.value(dataset).pipe(
    Match.when("software", () => "matching installed software"),
    Match.when("users", () => "matching the directory filter"),
    Match.when("patch", () => "devices in the matching patch states"),
    Match.when("usage", () => "with reported usage and licence status"),
    Match.orElse(() => "matching the current query"),
  );

const datasetRowsLabel = (dataset: string | undefined) =>
  Match.value(dataset).pipe(
    Match.when("software", () => "Applications"),
    Match.when("users", () => "Users"),
    Match.when("patch", () => "Patch states"),
    Match.when("usage", () => "Applications and licences"),
    Match.orElse(() => "Devices"),
  );

const formatUsage = (seconds: number | null | undefined) => {
  if (!isNumber(seconds)) return "—";

  if (seconds < 60) return "<1m";

  const minutes = Math.round(seconds / 60);

  if (minutes < 60) return minutes + "m";

  const hours = Math.floor(minutes / 60);
  const remainder = minutes % 60;

  return remainder === 0 ? hours + "h" : hours + "h " + remainder + "m";
};

const licenceStatusClass = (value: string | null | undefined) =>
  Match.value(value).pipe(
    Match.when("over-allocated", () => "text-warning-foreground"),
    Match.when("unused", () => "text-info"),
    Match.when("compliant", () => "text-success"),
    Match.orElse(() => "text-muted-foreground"),
  );

const licenceStatusText = (value: string | null | undefined) =>
  Match.value(value).pipe(
    Match.when("over-allocated", () => "Over-allocated"),
    Match.when("unused", () => "Unused"),
    Match.when("compliant", () => "Compliant"),
    Match.orElse(() => "Unknown"),
  );

const healthClass = (value: string | null | undefined) =>
  Match.value(value).pipe(
    Match.when("healthy", () => "text-success"),
    Match.when("attention", () => "text-warning"),
    Match.when("missing", () => "text-info"),
    Match.when("critical", () => "text-destructive"),
    Match.orElse(() => "text-muted-foreground"),
  );

const platformLabel = (value: string | null | undefined) =>
  Match.value(value).pipe(
    Match.when("apple", () => "Apple"),
    Match.when("win", () => "Windows"),
    Match.when("android", () => "Android"),
    Match.orElse((platform) => platform ?? "—"),
  );

const cellValue = (row: DashboardQueryRow, column: string, dataset: string | undefined) => {
  if (column === "platform") return platformLabel(row.platform);

  if (column === "managed")
    return isBoolean(row.managed) ? (row.managed ? "Managed" : "Unmanaged") : "—";

  if (column === "lastSeenAt")
    return isString(row.lastSeenAt) ? (
      <TimeHoverCard
        label="Last seen"
        value={row.lastSeenAt}
        focusable={false}
        class="w-auto whitespace-nowrap text-xs"
      />
    ) : (
      "—"
    );

  if (column === "enrolledAt")
    return isString(row.enrolledAt) ? (
      <TimeHoverCard
        label="Enrolled"
        value={row.enrolledAt}
        focusable={false}
        class="w-auto whitespace-nowrap text-xs"
      />
    ) : (
      "—"
    );

  if (column === "health")
    return (
      <span class={cn("capitalize", healthClass(row.health))}>
        {isString(row.health) ? row.health : "Unknown"}
      </span>
    );

  if (column === "status")
    return <span class="capitalize">{isString(row.status) ? row.status : "—"}</span>;

  if (column === "deviceCount") return isNumber(row.deviceCount) ? row.deviceCount : "—";

  if (column === "usageSeconds")
    return row.usageReported === false ? (
      <span class="text-muted-foreground" title="This platform does not report usage">
        —
      </span>
    ) : (
      formatUsage(row.usageSeconds)
    );

  if (column === "usedLast30Days")
    return row.usageReported === false
      ? "—"
      : isNumber(row.usedLast30Days)
        ? row.usedLast30Days
        : "—";

  if (column === "usedLast90Days")
    return row.usageReported === false
      ? "—"
      : isNumber(row.usedLast90Days)
        ? row.usedLast90Days
        : "—";

  if (column === "licenceStatus")
    return (
      <span class={cn("whitespace-nowrap", licenceStatusClass(row.licenceStatus))}>
        {licenceStatusText(row.licenceStatus)}
      </span>
    );

  if (column === "seatsOwned") return isNumber(row.seatsOwned) ? row.seatsOwned : "—";

  if (column === "seatsAvailable")
    return isNumber(row.seatsAvailable) ? row.seatsAvailable : "—";

  if (column === "lastUsedAt")
    return row.usageReported === false
      ? "—"
      : isString(row.lastUsedAt)
        ? row.lastUsedAt.slice(0, 10)
        : "—";

  if (column === "renewalAt")
    return isString(row.renewalAt) ? row.renewalAt.slice(0, 10) : "—";

  if (column === "name" && (dataset === "software" || dataset === "usage"))
    return (
      <span class="block min-w-0">
        <span class="block truncate font-medium text-foreground">{row.name}</span>
        <Show when={isString(row.bundleId)}>
          <span class="block max-w-56 truncate font-mono text-xs text-muted-foreground">
            {row.bundleId}
          </span>
        </Show>
      </span>
    );

  const value = {
    name: row.name,
    osVersion: row.osVersion,
    model: row.model,
    serial: row.serial,
    version: row.version,
    bundleId: row.bundleId,
    email: row.email,
    source: row.source,
  }[column];

  if (value === null || value === undefined || value === "") return "—";

  return String(value);
};

/**
 * The exact request a widget sends; shared with the page-level batch, the
 * dashboard export and the scheduled report renderer.
 */
export const dashboardWidgetQueryRequest = (widget: DashboardWidget): DashboardQueryRequest =>
  queryRequestForConfig(widget, resolveQueryConfig(widget.config));

/** Gallery table widgets render at most three rows. */
export const dashboardPreviewQueryRequest = (
  request: DashboardQueryRequest,
): DashboardQueryRequest => ({ ...request, limit: 3 });

/** The API caps one batch at 24 queries; extra widgets go in another request. */
const DASHBOARD_BATCH_LIMIT = 24;

export const dashboardWidgetRequestChunks = (
  requests: ReadonlyArray<DashboardQueryRequest>,
  options?: { readonly preview?: boolean },
): DashboardQueryRequest[][] => {
  const resolved = options?.preview ? requests.map(dashboardPreviewQueryRequest) : requests;
  const chunks: DashboardQueryRequest[][] = [];

  for (let index = 0; index < resolved.length; index += DASHBOARD_BATCH_LIMIT)
    chunks.push(resolved.slice(index, index + DASHBOARD_BATCH_LIMIT));

  return chunks;
};

type DashboardWidgetBatch = {
  readonly data: DashboardQueryResponse | undefined;
  readonly pending: boolean;
  readonly error: unknown;
  readonly retry: () => void;
};

type DashboardWidgetBatchMode = "full" | "preview";

type DashboardWidgetBatchContextValue = {
  readonly batchFor: (
    widget: DashboardWidget,
    mode: DashboardWidgetBatchMode,
  ) => DashboardWidgetBatch | undefined;
  readonly request: (mode: DashboardWidgetBatchMode) => void;
};

const DashboardWidgetBatchContext = createContext<DashboardWidgetBatchContextValue>();

/**
 * Injectable widget query dependencies. Rendering a widget in isolation
 * (tests, design previews) should not require a QueryClient or an API; provide
 * fakes here instead of replacing the query or enterprise modules.
 */
export type DashboardWidgetServices = {
  readonly useQueries: typeof useQueries;
  readonly useQuery: typeof useQuery;
  readonly queryDashboard: (
    tenantId: string,
    request: DashboardQueryRequest,
  ) => Promise<DashboardQueryResponse>;
  readonly queryDashboardBatch: (
    tenantId: string,
    requests: ReadonlyArray<DashboardQueryRequest>,
  ) => Promise<DashboardQueryBatchResponse>;
};

/**
 * Resolve the widget's query seams. A test can provide the whole seam object,
 * or only override the dashboards domain client through the enterprise
 * provider; the remaining query hooks stay the live implementations.
 */
const useDashboardWidgetServices = (): DashboardWidgetServices => {
  const provided = useContext(DashboardWidgetServicesProvider);
  const dashboards = useEnterprise().clients.dashboards;

  return (
    provided ?? {
      useQueries,
      useQuery,
      queryDashboard: (tenantId, request) => dashboards.queryDashboard(tenantId, request),
      queryDashboardBatch: (tenantId, requests) =>
        dashboards.queryDashboardBatch(tenantId, requests),
    }
  );
};

/** Provider for the widget query seams; defaults to the injected dashboards client. */
export const DashboardWidgetServicesProvider = createContext<DashboardWidgetServices | null>(null);

/**
 * Fetch every widget on a dashboard with one request.
 *
 * The provider is rendered only once the dashboard itself has loaded, so its
 * query options read a resolved widget list. Reading a pending async value
 * from a query's options is not allowed (TanStack reads them untracked).
 */
export function DashboardWidgetBatchProvider(props: {
  widgets: ReadonlyArray<DashboardWidget>;
  tenantId: string;
  /**
   * Widget results the caller already fetched (the overview endpoint returns
   * them with its dashboard). They seed the full-mode batch so the first
   * render has data without issuing the request that would duplicate it.
   * Preview mode uses different limits and is never seeded.
   */
  initialData?: DashboardQueryBatchResponse;
  initialDataUpdatedAt?: number;
  children?: JSX.Element;
}) {
  // Consumers register their rendering mode during component setup. Solid v2
  // requires an explicit opt-in for these intentional owned-scope writes.
  const [fullRequested, setFullRequested] = createSignal(false, { ownedWrite: true });
  const [previewRequested, setPreviewRequested] = createSignal(false, { ownedWrite: true });

  const requests = createMemo(() =>
    props.widgets.filter((widget) => widget.type !== "markdown").map(dashboardWidgetQueryRequest),
  );

  const groupsFor = (mode: DashboardWidgetBatchMode, options?: { readonly preview?: boolean }) =>
    dashboardWidgetRequestChunks(requests(), options).map((queries, chunk) => ({
      mode,
      chunk,
      queries,
    }));

  const activeGroups = createMemo(() => [
    ...(fullRequested() ? groupsFor("full") : []),
    ...(previewRequested() ? groupsFor("preview", { preview: true }) : []),
  ]);

  const initialBatch = (group: {
    readonly mode: DashboardWidgetBatchMode;
    readonly chunk: number;
    readonly queries: ReadonlyArray<DashboardQueryRequest>;
  }) => {
    if (group.mode !== "full" || !props.initialData) return undefined;

    const start = group.chunk * DASHBOARD_BATCH_LIMIT;
    const results = props.initialData.results.slice(start, start + group.queries.length);

    // A short response cannot describe this chunk (for example a dashboard
    // edited between the overview read and this render), so let the normal
    // batch load it instead of rendering results against the wrong widgets.
    return results.length === group.queries.length ? { results } : undefined;
  };

  const services = useDashboardWidgetServices();
  const batches = services.useQueries(() => ({
    queries: activeGroups().map((group) => {
      const initial = initialBatch(group);

      return {
        queryKey: enterpriseKeys.dashboardQueryBatch(props.tenantId, group.queries),
        queryFn: () => services.queryDashboardBatch(props.tenantId, group.queries),
        ...(initial
          ? { initialData: initial, initialDataUpdatedAt: props.initialDataUpdatedAt }
          : {}),
      };
    }),
  }));

  const activeGroupIndex = createMemo(
    () =>
      new Map(
        activeGroups().map((group, index) => [`${group.mode}:${group.chunk}`, index] as const),
      ),
  );

  const batchIndex = createMemo(
    () =>
      new Map(
        props.widgets
          .filter((widget) => widget.type !== "markdown")
          .map((widget, index) => [widget.id, index] as const),
      ),
  );

  const batchFor: DashboardWidgetBatchContextValue["batchFor"] = (widget, mode) => {
    const index = batchIndex().get(widget.id);

    if (index === undefined) return undefined;

    const chunk = Math.floor(index / DASHBOARD_BATCH_LIMIT);
    const offset = index % DASHBOARD_BATCH_LIMIT;
    const groupIndex = () => activeGroupIndex().get(`${mode}:${chunk}`);
    const batch = () => {
      const index = groupIndex();

      return index === undefined ? undefined : batches[index];
    };

    return {
      get data() {
        const current = batch();

        return current ? settledQueryData(current)?.results[offset] : undefined;
      },
      get pending() {
        return batch()?.isPending ?? true;
      },
      get error() {
        return batch()?.error;
      },
      retry: () => void batch()?.refetch(),
    };
  };

  const context: DashboardWidgetBatchContextValue = {
    batchFor,
    request: (mode) => {
      if (mode === "preview") setPreviewRequested(true);
      else setFullRequested(true);
    },
  };

  return (
    <DashboardWidgetBatchContext value={context}>{props.children}</DashboardWidgetBatchContext>
  );
}

/** The shared batch lookup; present only inside the provider. */
export const useDashboardWidgetBatch = (options?: { readonly preview?: boolean }) => {
  const context = useContext(DashboardWidgetBatchContext);
  const mode = options?.preview ? "preview" : "full";

  if (!isServer) context?.request(mode);

  return context ? (widget: DashboardWidget) => context.batchFor(widget, mode) : undefined;
};

export function DashboardWidgetView(props: {
  widget: DashboardWidget;
  tenantId: string;
  /** Present when the page fetched every widget with one batched request. */
  batch?: DashboardWidgetBatch;
}) {
  const config = createMemo(() =>
    props.widget.type === "markdown" ? {} : resolveQueryConfig(props.widget.config),
  );
  const dataset = createMemo(() => config().dataset ?? "devices");
  const queryRequest = createMemo(() => queryRequestForConfig(props.widget, config()));
  const markdown = createMemo(() =>
    props.widget.type === "markdown" ? markdownOf(props.widget) : "",
  );

  const columns = createMemo(() => {
    const configured = config().columns;

    return configured && configured.length > 0 ? configured : defaultColumns(dataset());
  });

  const services = useDashboardWidgetServices();
  const result = services.useQuery(() => ({
    queryKey: enterpriseKeys.dashboardQuery(props.tenantId, queryRequest()),
    queryFn: () => services.queryDashboard(props.tenantId, queryRequest()),
    enabled: !isServer && !props.batch && props.widget.type !== "markdown",
  }));

  const data = () => props.batch?.data ?? settledQueryData(result);
  const pending = () => props.batch?.pending ?? result.isPending;
  const error = () => props.batch?.error ?? result.error;
  const retry = () => (props.batch ? props.batch.retry() : void result.refetch());

  return (
    <Show when={props.widget.type !== "markdown"} fallback={<Markdown content={markdown()} />}>
      <Show
        when={!pending()}
        fallback={
          <div
            role="status"
            aria-label="Loading widget data"
            class="h-16 animate-pulse rounded-lg bg-surface"
          />
        }
      >
        <Show
          when={!error()}
          fallback={
            <div class="rounded-lg border border-destructive/20 bg-destructive/[0.05] p-3 text-xs">
              <p class="font-medium text-destructive">
                {errorPresentation(raisedFailure(error())).title}
              </p>
              <p class="mt-0.5 text-muted-foreground">
                {errorPresentation(raisedFailure(error())).message}
              </p>
              <Button type="button" class="mt-2" onClick={() => retry()}>
                Try again
              </Button>
            </div>
          }
        >
          <Show when={data()}>
            {(data) => (
              <Show
                when={props.widget.type !== "stat"}
                fallback={
                  <div class="flex h-full flex-col justify-center">
                    <p class="text-3xl font-semibold leading-none tracking-tighter tabular-nums text-foreground">
                      {data().total}
                    </p>
                    <p class="mt-1.5 text-xs text-muted-foreground">
                      {config().label ?? datasetNoun(dataset())}
                    </p>
                    <p class="mt-0.5 text-xs text-muted-foreground">{datasetCaption(dataset())}</p>
                  </div>
                }
              >
                <Show
                  when={props.widget.type !== "pie"}
                  fallback={<PieBuckets buckets={data().buckets} total={data().total} />}
                >
                  <Show
                    when={data().rows.length > 0}
                    fallback={
                      <div class="flex h-full items-center justify-center px-3 text-center text-xs text-muted-foreground">
                        {dataset() === "usage"
                          ? "No licensed titles or reported usage yet. Add a licence or let a macOS device report usage."
                          : "No rows match this query."}
                      </div>
                    }
                  >
                    <WidgetTable
                      rows={data().rows}
                      columns={columns()}
                      dataset={dataset()}
                      total={data().total}
                      pending={pending()}
                    />
                  </Show>
                </Show>
              </Show>
            )}
          </Show>
        </Show>
      </Show>
    </Show>
  );
}

/** Fallback row height until the card's rows have been measured. */
export const WIDGET_TABLE_ROW_HEIGHT = 28;

/** Cards are small, so the window starts here until the card measures itself. */
const WIDGET_TABLE_DEFAULT_VIEWPORT = 240;

/** Hard ceiling on mounted rows even if a card somehow measures as huge. */
const WIDGET_TABLE_MAX_RENDERED_ROWS = 24;

/** Below this, every row stays mounted so the table reads as plain markup. */
const WIDGET_TABLE_VIRTUALIZE_THRESHOLD = 20;

/**
 * A dashboard widget table whose DOM is bounded by the card, not the query.
 *
 * A table widget may request up to 500 rows, while the card only shows a
 * handful. Mounting every cell made a dashboard with several tables spend most
 * of its render time on rows nobody can see. Rows outside the measured window
 * are replaced with spacer rows, matching the fleet table's approach.
 */
function WidgetTable(props: {
  rows: ReadonlyArray<DashboardQueryRow>;
  columns: ReadonlyArray<string>;
  dataset: string | undefined;
  total: number;
  pending: boolean;
}) {
  const [scrollTop, setScrollTop] = createSignal(0);
  const [viewportHeight, setViewportHeight] = createSignal(WIDGET_TABLE_DEFAULT_VIEWPORT);
  const [rowHeights, setRowHeights] = createSignal<Record<string, number>>({});
  let viewportRef: HTMLDivElement | undefined;
  let rowResizeObserver: ResizeObserver | undefined;

  const virtualized = () => props.rows.length > WIDGET_TABLE_VIRTUALIZE_THRESHOLD;

  /** Prefix sums over measured row heights, like the fleet table. */
  const rowOffsets = createMemo(() => {
    const heights = rowHeights();
    const offsets = new Array<number>(props.rows.length + 1);
    offsets[0] = 0;

    for (let index = 0; index < props.rows.length; index++)
      offsets[index + 1] =
        offsets[index]! + (heights[props.rows[index]!.id] ?? WIDGET_TABLE_ROW_HEIGHT);

    return offsets;
  });

  const renderWindow = createMemo(() =>
    virtualized()
      ? getTableRenderWindow({
          rowCount: props.rows.length,
          offsets: rowOffsets(),
          // The scroll container includes the sticky header. Row offsets start
          // at the first body row, so both ends of the viewport shed it.
          scrollTop: Math.max(0, scrollTop() - TABLE_HEADER_HEIGHT),
          viewportHeight: Math.max(1, viewportHeight() - TABLE_HEADER_HEIGHT),
          overscan: 4,
          maxRows: WIDGET_TABLE_MAX_RENDERED_ROWS,
        })
      : { start: 0, end: props.rows.length, top: 0, bottom: 0 },
  );
  const rendered = createMemo(() => props.rows.slice(renderWindow().start, renderWindow().end));

  /**
   * Measure rendered rows so a wrapped cell does not desynchronise the window
   * from the scroll offset. Only mounted rows are observed; the observer is
   * created lazily and disconnected with the card.
   */
  const observeRow = () => {
    let element: HTMLTableRowElement | undefined;

    // Registered in the row factory (the For item owner), not in the ref
    // callback: Solid 2 does not allow cleanup registration from a ref.
    onCleanup(() => {
      if (element) rowResizeObserver?.unobserve(element);
    });

    return (next: HTMLTableRowElement) => {
      element = next;

      if (typeof ResizeObserver === "undefined") return;

      rowResizeObserver ??= new ResizeObserver((entries) => {
        const updates: Record<string, number> = {};

        for (const entry of entries) {
          const id = (entry.target as HTMLElement).dataset.widgetRowId;
          const height = Math.max(WIDGET_TABLE_ROW_HEIGHT, Math.ceil(entry.contentRect.height));

          if (id && height > 0) updates[id] = height;
        }

        if (Object.keys(updates).length === 0) return;

        setRowHeights((previous) => {
          let changed = false;
          const next = { ...previous };

          for (const [id, height] of Object.entries(updates)) {
            if (next[id] === height) continue;

            next[id] = height;
            changed = true;
          }

          return changed ? next : previous;
        });
      });

      rowResizeObserver.observe(next);
    };
  };

  onSettled(() => {
    const element = viewportRef;

    if (!element || typeof ResizeObserver === "undefined") return;

    const observer = new ResizeObserver(() => {
      if (element.clientHeight > 0) setViewportHeight(element.clientHeight);
    });

    observer.observe(element);

    return () => {
      observer.disconnect();
      rowResizeObserver?.disconnect();
      rowResizeObserver = undefined;
    };
  });

  return (
    <div class="flex h-full min-h-0 flex-col">
      <div
        ref={viewportRef}
        data-widget-table-viewport=""
        class="min-h-0 flex-1 overflow-auto overscroll-contain"
        aria-busy={props.pending ? "true" : undefined}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
      >
        <table class="w-full text-xs" aria-rowcount={props.rows.length + 1}>
          <caption class="sr-only">{datasetRowsLabel(props.dataset)} matching this widget</caption>
          <thead class="text-left text-xs uppercase tracking-widest text-muted-foreground">
            <tr aria-rowindex="1">
              <For each={props.columns}>
                {(column) => (
                  <th scope="col" class="whitespace-nowrap px-1.5 py-1.5 font-medium">
                    {columnsFor(props.dataset).get(column) ?? column}
                  </th>
                )}
              </For>
            </tr>
          </thead>
          <tbody class="divide-y divide-border">
            <Show when={renderWindow().top > 0}>
              <tr
                aria-hidden="true"
                class="h-(--widget-table-gap)"
                style={{ "--widget-table-gap": `${renderWindow().top}px` }}
              >
                <td colspan={Math.max(props.columns.length, 1)} class="p-0" />
              </tr>
            </Show>
            <For each={rendered()}>
              {(row, index) => (
                <tr
                  ref={observeRow()}
                  data-widget-row-id={row.id}
                  aria-rowindex={renderWindow().start + index() + 2}
                  class="transition-colors duration-150 ease-swift hover:bg-hover"
                >
                  <For each={props.columns}>
                    {(column) => (
                      <td class="max-w-48 px-1.5 py-1.5 text-muted-foreground">
                        {cellValue(row, column, props.dataset)}
                      </td>
                    )}
                  </For>
                </tr>
              )}
            </For>
            <Show when={renderWindow().bottom > 0}>
              <tr
                aria-hidden="true"
                class="h-(--widget-table-gap)"
                style={{ "--widget-table-gap": `${renderWindow().bottom}px` }}
              >
                <td colspan={Math.max(props.columns.length, 1)} class="p-0" />
              </tr>
            </Show>
          </tbody>
        </table>
      </div>
      <p role="status" class="mt-1.5 text-xs text-muted-foreground">
        {props.rows.length} of {props.total} rows
      </p>
    </div>
  );
}

function PieBuckets(props: {
  buckets: ReadonlyArray<{ label: string; value: number }>;
  total: number;
}) {
  const slices = createMemo(() => {
    const total = props.buckets.reduce((sum, bucket) => sum + bucket.value, 0);

    if (total <= 0) return [];
    let offset = 0;

    return props.buckets.map((bucket, index) => {
      const start = (offset / total) * 100;
      offset += bucket.value;
      const end = (offset / total) * 100;

      return { ...bucket, start, end, color: CHART_COLORS[index % CHART_COLORS.length] };
    });
  });

  const gradient = () =>
    slices()
      .map((slice) => `${slice.color} ${slice.start}% ${slice.end}%`)
      .join(", ");

  return (
    <Show
      // A zero total yields no slices, and `conic-gradient()` with no stops is
      // invalid CSS, so the empty case has to fall back rather than paint.
      when={slices().length > 0}
      fallback={
        <div class="flex h-full items-center justify-center text-xs text-muted-foreground">
          No data to chart.
        </div>
      }
    >
      <div class="flex h-full flex-wrap items-center gap-4">
        <div
          class="relative size-28 shrink-0 rounded-full bg-(--chart-bg)"
          style={{
            "--chart-bg": `conic-gradient(${gradient()})`,
          }}
          role="img"
          aria-label={props.buckets.map((bucket) => `${bucket.label}: ${bucket.value}`).join(", ")}
        >
          <div class="absolute inset-1/4 flex flex-col items-center justify-center rounded-full bg-card">
            <span class="text-lg font-semibold leading-none tabular-nums">{props.total}</span>
            <span class="mt-0.5 text-xs uppercase tracking-wide text-muted-foreground">total</span>
          </div>
        </div>
        <div class="min-w-0 flex-1 space-y-1.5">
          <For each={slices()}>
            {(slice) => (
              <div class="flex items-center gap-2 text-xs">
                <span
                  class="size-2 shrink-0 rounded-full bg-(--chart-color)"
                  style={{ "--chart-color": slice.color }}
                  aria-hidden="true"
                />
                <span class="min-w-0 flex-1 truncate text-muted-foreground">{slice.label}</span>
                <span class="tabular-nums text-foreground">{slice.value}</span>
              </div>
            )}
          </For>
        </div>
      </div>
    </Show>
  );
}
