// @vitest-environment happy-dom
import { createComponent, flush } from "solid-js";
import { render } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { createEnterpriseServices, EnterpriseProvider } from "~/lib/enterprise/context";
import type { createDashboardsClient } from "~/lib/enterprise/dashboards";
import type { JSX } from "@solidjs/web";
import { Option } from "effect";
import { WidgetId } from "@mattrax/crypto";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { dashboardQueryForWidget } from "@mattrax/enterprise-domain/client";
import type {
  DashboardQueryBatchResponse,
  DashboardQueryRequest,
  DashboardQueryResponse,
  DashboardWidget,
  DashboardWidgetConfig,
} from "@mattrax/enterprise-domain/client";
import { asFake, recorder } from "../../../../../packages/config/testing/recorder.ts";
import { installGlobals } from "../../../../../packages/config/testing/globals.ts";
import {
  WIDGET_TABLE_ROW_HEIGHT,
  createDashboardWidgetConfigResolver,
  DashboardWidgetBatchProvider,
  DashboardWidgetServicesProvider,
  DashboardWidgetView,
  dashboardPreviewQueryRequest,
  dashboardWidgetQueryRequest,
  dashboardWidgetRequestChunks,
  useDashboardWidgetBatch,
} from "./widget";
import { TABLE_HEADER_HEIGHT } from "~/components/mdm/table-render-window";
import type { DashboardWidgetServices } from "./widget";

type CapturedQuery = {
  queryKey: readonly [
    "enterprise",
    "dashboard-query-batch",
    string,
    ReadonlyArray<DashboardQueryRequest>,
  ];
  queryFn: () => Promise<DashboardQueryBatchResponse>;
};

let queriesOptions: (() => { queries: CapturedQuery[] }) | undefined;
const cleanups: Array<() => void> = [];

/** Fakes supplied through the widget's injectable query seams. */
const useQueries = recorder((options: () => { queries: CapturedQuery[] }) => {
  queriesOptions = options;

  return [];
});

const useQuery = recorder(() => ({
  data: undefined,
  isSuccess: false,
  isPending: true,
  error: undefined,
  refetch: recorder(),
}));

const queryDashboard = recorder(async (_tenantId: string, _request: DashboardQueryRequest) => ({
  total: 0,
  rows: [],
  buckets: [],
}));

const queryDashboardBatch = recorder(
  async (_tenantId: string, _requests: ReadonlyArray<DashboardQueryRequest>) => ({ results: [] }),
);

const services: DashboardWidgetServices = {
  useQueries: asFake<DashboardWidgetServices["useQueries"]>(useQueries),
  useQuery: asFake<DashboardWidgetServices["useQuery"]>(useQuery),
  queryDashboard,
  queryDashboardBatch,
};

const withServices = (child: () => JSX.Element) =>
  createComponent(DashboardWidgetServicesProvider, {
    value: services,
    get children() {
      return child();
    },
  });

const renderHtml = (view: () => JSX.Element) => {
  const container = document.createElement("div");

  document.body.append(container);
  cleanups.push(render(view, container));
  flush();

  return { html: container.innerHTML, text: container.textContent ?? "" };
};

const COLUMNS = [
  "name",
  "platform",
  "osVersion",
  "status",
  "health",
  "lastSeenAt",
  "enrolledAt",
  "model",
  "serial",
];

const countedConfig = () => {
  const accesses = { dataset: 0, columns: 0, limit: 0 };
  const config: DashboardWidgetConfig = {
    get dataset(): DashboardWidgetConfig["dataset"] {
      accesses.dataset += 1;

      return "devices";
    },
    get columns() {
      accesses.columns += 1;

      return COLUMNS;
    },
    get limit() {
      accesses.limit += 1;

      return 200;
    },
  };

  return { config, accesses };
};

const widget = (
  overrides: Partial<Omit<DashboardWidget, "id">> & { id?: string } = {},
): DashboardWidget => ({
  type: "table",
  title: "Devices",
  config: {
    dataset: "devices",
    query: { all: [] },
    columns: COLUMNS,
    limit: 200,
  },
  x: 0,
  y: 0,
  w: 12,
  h: 4,
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
  ...overrides,
  id: WidgetId.fromParam(overrides.id ?? "widget-1"),
});

const rows = Array.from({ length: 200 }, (_, index) => ({
  id: `device-${index}`,
  name: `Device ${index}`,
  platform: "apple",
  osVersion: "15.1",
  status: "active",
  health: "healthy",
  lastSeenAt: "2026-01-01T00:00:00.000Z",
  enrolledAt: "2026-01-01T00:00:00.000Z",
  model: "MacBook Pro",
  serial: `SERIAL-${index}`,
}));

const batch = {
  data: { total: 200, rows, buckets: [] },
  pending: false,
  error: undefined,
  retry: recorder(),
};

const batchOf = (data: DashboardQueryResponse) => ({ ...batch, data });

function ModeConsumer(props: { preview?: boolean }) {
  useDashboardWidgetBatch({ preview: props.preview });

  return document.createElement("span");
}

function FullWidgetConsumer(props: { widget: DashboardWidget; tenantId: string }) {
  const batchFor = useDashboardWidgetBatch();

  return createComponent(DashboardWidgetView, {
    widget: props.widget,
    tenantId: props.tenantId,
    batch: batchFor?.(props.widget),
  });
}

const renderProvider = (widgets: ReadonlyArray<DashboardWidget>, preview: boolean) =>
  renderHtml(() =>
    withServices(() =>
      createComponent(DashboardWidgetBatchProvider, {
        widgets,
        tenantId: "tenant-1",
        get children() {
          return createComponent(ModeConsumer, { preview });
        },
      }),
    ),
  );

const capturedRequests = () => {
  const options = queriesOptions?.();

  if (!options) throw new Error("Expected useQueries options to be captured");

  return options.queries.map((query) => query.queryKey[3]);
};

beforeEach(() => {
  queriesOptions = undefined;
  useQueries.mockClear();
  useQuery.mockClear();
  queryDashboard.mockClear();
  queryDashboardBatch.mockClear();
  queryDashboard.mockResolvedValue({ total: 0, rows: [], buckets: [] });
  queryDashboardBatch.mockResolvedValue({ results: [] });
});

afterEach(() => {
  for (const dispose of cleanups.splice(0).reverse()) dispose();

  document.body.replaceChildren();
});

describe("dashboard widget config decoding", () => {
  it("decodes an immutable config once and decodes a new version again", () => {
    const decode = recorder((_config: unknown) => Option.some({}));
    const resolve = createDashboardWidgetConfigResolver(decode);
    const first = { limit: 200 };
    const second = { limit: 100 };

    expect(resolve(first)).toBe(resolve(first));
    expect(decode).toHaveBeenCalledTimes(1);

    resolve(second);

    expect(decode).toHaveBeenCalledTimes(2);
  });

  it("bounds the mounted cells of a 200-row, nine-column table", () => {
    const probe = countedConfig();

    dashboardWidgetQueryRequest(widget({ config: probe.config }));

    expect(Object.values(probe.accesses).every((count) => count > 0)).toBe(true);

    const { config, accesses } = countedConfig();
    const { html, text } = renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: widget({ config }),
          tenantId: "tenant-1",
          batch,
        }),
      ),
    );

    // The card is clipped, so only the measured window is mounted. 24 rows is
    // the hard cap; a nine-column table therefore stays far below 1,800 cells.
    const cells = html.match(/<td/g) ?? [];

    expect(cells.length).toBeGreaterThan(0);
    expect(cells.length).toBeLessThanOrEqual(24 * COLUMNS.length);
    expect(html).toContain('scope="col"');
    expect(html).toContain("Devices matching this widget");
    expect(html).toContain('aria-rowcount="201"');
    expect(text).toContain("200 of 200 rows");
    expect(accesses).toEqual(probe.accesses);
  });

  it("uses measured row heights when the observer reports taller rows", () => {
    class StubResizeObserver {
      static instances: StubResizeObserver[] = [];
      readonly targets = new Set<Element>();

      constructor(readonly callback: ResizeObserverCallback) {
        StubResizeObserver.instances.push(this);
      }

      observe(target: Element) {
        this.targets.add(target);
      }

      unobserve(target: Element) {
        this.targets.delete(target);
      }

      disconnect() {
        this.targets.clear();
      }
    }

    const restore = installGlobals({ ResizeObserver: StubResizeObserver });
    const container = document.createElement("div");

    document.body.append(container);

    try {
      cleanups.push(
        render(
          () =>
            withServices(() =>
              createComponent(DashboardWidgetView, {
                widget: widget(),
                tenantId: "tenant-1",
                batch,
              }),
            ),
          container,
        ),
      );
      flush();

      const rowObserver = StubResizeObserver.instances.find((observer) =>
        [...observer.targets].some(
          (target) => (target as HTMLElement).dataset.widgetRowId !== undefined,
        ),
      );

      expect(rowObserver).toBeTruthy();

      // Every initially mounted row becomes 60px tall, as a wrapped cell would.
      rowObserver!.callback(
        [...rowObserver!.targets].map((target) =>
          asFake<ResizeObserverEntry>({
            target,
            contentRect: asFake<DOMRectReadOnly>({
              height: 60,
              width: 200,
              top: 0,
              left: 0,
              bottom: 60,
              right: 200,
              x: 0,
              y: 0,
            }),
            borderBoxSize: [],
            contentBoxSize: [],
            devicePixelContentBoxSize: [],
          }),
        ),
        asFake<ResizeObserver>(rowObserver!),
      );
      flush();

      const viewport = container.querySelector<HTMLElement>("[data-widget-table-viewport]")!;

      viewport.scrollTop = TABLE_HEADER_HEIGHT + 60 * 6;
      viewport.dispatchEvent(new Event("scroll"));
      flush();

      const first = container.querySelector("tbody tr[aria-rowindex]");

      // Six 60px rows scrolled away, four rows of overscan: row 2 is first.
      // The 28px fallback would have placed the window much later (row 8).
      expect(Number(first?.getAttribute("aria-rowindex"))).toBe(4);
    } finally {
      restore();
      StubResizeObserver.instances = [];
    }
  });

  it("keeps the row window aligned when the header scrolls away", () => {
    const container = document.createElement("div");

    document.body.append(container);
    cleanups.push(
      render(
        () =>
          withServices(() =>
            createComponent(DashboardWidgetView, {
              widget: widget(),
              tenantId: "tenant-1",
              batch,
            }),
          ),
        container,
      ),
    );
    flush();

    const viewport = container.querySelector<HTMLElement>("[data-widget-table-viewport]");
    expect(viewport).toBeTruthy();

    // Scroll past the header and five rows. The window must start at row 1
    // (five visible minus overscan), not row 2: the scroll offset includes the
    // header but the row offsets do not.
    viewport!.scrollTop = TABLE_HEADER_HEIGHT + WIDGET_TABLE_ROW_HEIGHT * 5;
    viewport!.dispatchEvent(new Event("scroll"));
    flush();

    const first = container.querySelector("tbody tr[aria-rowindex]");

    expect(Number(first?.getAttribute("aria-rowindex"))).toBe(3);
  });

  it("keeps every row mounted below the virtualization threshold", () => {
    const small = rows.slice(0, 9);

    const { html, text } = renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: widget({ config: { dataset: "devices", columns: COLUMNS, limit: 9 } }),
          tenantId: "tenant-1",
          batch: batchOf({ total: 9, rows: small, buckets: [] }),
        }),
      ),
    );

    expect(html.match(/<td/g)).toHaveLength(9 * COLUMNS.length);
    expect(text).toContain("9 of 9 rows");
  });

  it("degrades a widget whose stored config predates the typed fields", () => {
    const legacy = widget({ config: {} });

    expect(dashboardWidgetQueryRequest(legacy)).toEqual(dashboardQueryForWidget(legacy));

    const { html } = renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: legacy,
          tenantId: "tenant-1",
          batch,
        }),
      ),
    );

    expect(html).toContain("Devices matching this widget");
  });

  it("shares one decode between the batch provider and its widget view", () => {
    const probe = countedConfig();

    dashboardWidgetQueryRequest(widget({ config: probe.config }));

    const { config, accesses } = countedConfig();
    const device = widget({ config });

    renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetBatchProvider, {
          widgets: [device],
          tenantId: "tenant-1",
          get children() {
            return createComponent(FullWidgetConsumer, {
              widget: device,
              tenantId: "tenant-1",
            });
          },
        }),
      ),
    );

    expect(accesses).toEqual(probe.accesses);
  });
});

describe("dashboard widget query requests", () => {
  it.each([
    { dataset: "devices", query: { all: [] }, limit: 200 },
    {
      dataset: "software",
      query: { any: [{ field: "status", op: "eq", value: "enrolled" }] },
      limit: 25,
    },
    { dataset: "users", userFilter: { status: "active", source: "entra" }, limit: 10 },
    { dataset: "devices", dimension: "platform", limit: 50 },
    {},
  ] satisfies ReadonlyArray<DashboardWidgetConfig>)(
    "keeps full-dashboard request semantics for $dataset",
    (config) => {
      const device = widget({ config });

      expect(dashboardWidgetQueryRequest(device)).toEqual(dashboardQueryForWidget(device));
    },
  );

  it("requests buckets for a count with a breakdown but keeps one projected row", () => {
    const device = widget({
      type: "stat",
      config: { dataset: "devices", dimension: "platform" },
    });
    const request = dashboardWidgetQueryRequest(device);

    expect(request).toEqual(dashboardQueryForWidget(device));
    expect(request).toMatchObject({ groupBy: "platform", limit: 1, countOnly: false });
  });

  it("clamps preview rows without mutating the full request or dropping count-only stats", () => {
    const request: DashboardQueryRequest = {
      dataset: "devices",
      query: { all: [] },
      userFilter: undefined,
      groupBy: undefined,
      limit: 200,
      countOnly: true,
    };

    const preview = dashboardPreviewQueryRequest(request);

    expect(preview).toEqual({ ...request, limit: 3 });
    expect(preview).not.toBe(request);
    expect(request.limit).toBe(200);
    expect(preview.countOnly).toBe(true);
  });
});

describe("dashboard widget batch modes", () => {
  it("activates only three-row queries for gallery preview consumers", () => {
    const devices = [
      widget({ id: "table", config: { dataset: "devices", limit: 200 } }),
      widget({ id: "stat", type: "stat", config: { dataset: "devices", limit: 50 } }),
      widget({ id: "note", type: "markdown", config: { markdown: "# Note" } }),
    ];

    renderProvider(devices, true);

    expect(capturedRequests()).toEqual([
      [
        expect.objectContaining({ limit: 3, countOnly: false }),
        expect.objectContaining({ limit: 3, countOnly: true }),
      ],
    ]);
  });

  it("activates only existing-limit queries for full-dashboard consumers", () => {
    const devices = [
      widget({ id: "table", config: { dataset: "devices", limit: 200 } }),
      widget({ id: "default", config: { dataset: "software" } }),
      widget({ id: "stat", type: "stat", config: { dataset: "devices", limit: 50 } }),
    ];

    renderProvider(devices, false);

    expect(capturedRequests()).toEqual([
      [
        expect.objectContaining({ limit: 200, countOnly: false }),
        expect.objectContaining({ limit: undefined, countOnly: false }),
        expect.objectContaining({ limit: 50, countOnly: true }),
      ],
    ]);
  });
});

describe("dashboard widget request chunks", () => {
  it("clamps every preview row request to three while preserving count-only stats", () => {
    const devices = [
      widget({ id: "table", config: { dataset: "devices", limit: 200 } }),
      widget({ id: "default", config: { dataset: "software" } }),
      widget({ id: "stat", type: "stat", config: { dataset: "devices", limit: 50 } }),
      widget({ id: "note", type: "markdown", config: { markdown: "# Note" } }),
    ];
    const requests = devices.flatMap((device) =>
      device.type === "markdown" ? [] : [dashboardWidgetQueryRequest(device)],
    );

    expect(dashboardWidgetRequestChunks(requests, { preview: true })).toEqual([
      [
        expect.objectContaining({ limit: 3, countOnly: false }),
        expect.objectContaining({ limit: 3, countOnly: false }),
        expect.objectContaining({ limit: 3, countOnly: true }),
      ],
    ]);
  });

  it("keeps configured and default limits for full dashboards", () => {
    const devices = [
      widget({ id: "table", config: { dataset: "devices", limit: 200 } }),
      widget({ id: "default", config: { dataset: "software" } }),
      widget({ id: "stat", type: "stat", config: { dataset: "devices", limit: 50 } }),
    ];
    const requests = devices.map(dashboardWidgetQueryRequest);

    expect(dashboardWidgetRequestChunks(requests)).toEqual([
      [
        expect.objectContaining({ limit: 200, countOnly: false }),
        expect.objectContaining({ limit: undefined, countOnly: false }),
        expect.objectContaining({ limit: 50, countOnly: true }),
      ],
    ]);
  });

  it("preserves 24-query batching in both modes", () => {
    const devices = Array.from({ length: 25 }, (_, index) =>
      widget({ id: `widget-${index}`, config: { dataset: "devices", limit: 200 } }),
    );
    const requests = devices.map(dashboardWidgetQueryRequest);
    const preview = dashboardWidgetRequestChunks(requests, { preview: true });
    const full = dashboardWidgetRequestChunks(requests);

    expect(preview.map((chunk) => chunk.length)).toEqual([24, 1]);
    expect(preview.flat().every((request) => request.limit === 3)).toBe(true);
    expect(full.map((chunk) => chunk.length)).toEqual([24, 1]);
    expect(full.flat().every((request) => request.limit === 200)).toBe(true);
  });
});

describe("dashboard pie widget", () => {
  const pie = () =>
    widget({
      type: "pie",
      title: "Platforms",
      config: { dataset: "devices", dimension: "platform" },
    });

  const renderPie = (data: DashboardQueryResponse) =>
    renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: pie(),
          tenantId: "tenant-1",
          batch: batchOf(data),
        }),
      ),
    );

  it("shows a no-data state instead of an empty conic-gradient when every bucket is zero", () => {
    const { html, text } = renderPie({
      total: 0,
      rows: [],
      buckets: [
        { label: "macOS", value: 0 },
        { label: "Windows", value: 0 },
      ],
    });

    expect(text).toContain("No data to chart.");
    // `conic-gradient()` with zero stops is invalid CSS, so nothing may paint.
    expect(html).not.toContain("conic-gradient");
    expect(html).not.toContain("macOS");
  });

  it("paints ring segments and lists the legend when buckets have values", () => {
    const { html, text } = renderPie({
      total: 10,
      rows: [],
      buckets: [
        { label: "macOS", value: 6 },
        { label: "Windows", value: 4 },
      ],
    });

    expect(html).toContain('stroke="var(--chart-1)"');
    expect(html).toContain('stroke="var(--chart-6)"');
    expect(html).toContain("devices by category");
    expect(html).not.toContain("No data to chart.");
    expect(text).toContain("macOS");
    expect(text).toContain("Windows");
    expect(text).toContain("10");
    expect(text).toContain("60%");
    expect(text).toContain("40%");
  });

  it("uses status tones only for labels that carry status meaning", () => {
    const { html } = renderPie({
      total: 10,
      rows: [],
      buckets: [
        { label: "Healthy", value: 6 },
        { label: "Critical", value: 4 },
      ],
    });

    expect(html).toContain('stroke="var(--chart-positive)"');
    expect(html).toContain('stroke="var(--chart-negative)"');
  });
});

describe("dashboard bar widget", () => {
  const renderBar = (data: DashboardQueryResponse) =>
    renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: widget({
            type: "bar",
            title: "Platforms",
            config: { dataset: "devices", dimension: "platform" },
          }),
          tenantId: "tenant-1",
          batch: batchOf(data),
        }),
      ),
    );

  it("renders ranked columns with the leading share in the headline", () => {
    const { html, text } = renderBar({
      total: 10,
      rows: [],
      buckets: [
        { label: "macOS", value: 6 },
        { label: "Windows", value: 4 },
      ],
    });

    expect(html).toContain("dashboard-chart-bar");
    expect(html).toContain("devices by category");
    expect(text).toContain("macOS");
    expect(text).toContain("Windows");
    expect(text).toContain("60%");
    expect(text).toContain("10");
  });

  it("keeps the empty state when no bucket has a value", () => {
    const { text } = renderBar({ total: 0, rows: [], buckets: [{ label: "macOS", value: 0 }] });

    expect(text).toContain("No data to chart.");
  });

  it("tones status bars semantically", () => {
    const { html } = renderBar({
      total: 10,
      rows: [],
      buckets: [
        { label: "Healthy", value: 6 },
        { label: "Critical", value: 4 },
      ],
    });

    expect(html).toContain("var(--chart-positive)");
    expect(html).toContain("var(--chart-negative)");
  });
});

describe("dashboard count widget", () => {
  it("renders the leading bucket when a count has a breakdown", () => {
    const { html, text } = renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: widget({
            type: "stat",
            title: "Fleet",
            config: { dataset: "devices", label: "devices", dimension: "platform" },
          }),
          tenantId: "tenant-1",
          batch: batchOf({
            total: 10,
            rows: [],
            buckets: [
              { label: "macOS", value: 6 },
              { label: "Windows", value: 4 },
            ],
          }),
        }),
      ),
    );

    expect(text).toContain("10");
    expect(text).toContain("60%");
    expect(text).toContain("macOS");
    expect(html).toContain('role="img"');
  });
});

describe("dashboard usage widget", () => {
  const usageWidget = () =>
    widget({
      title: "Usage",
      config: {
        dataset: "usage",
        query: { all: [] },
        licenceStatus: "over-allocated",
        columns: ["name", "usageSeconds", "licenceStatus", "seatsOwned", "deviceCount"],
      },
    });

  it("sends the licence filter with the usage dataset", () => {
    expect(dashboardWidgetQueryRequest(usageWidget())).toMatchObject({
      dataset: "usage",
      licenceStatus: "over-allocated",
    });
  });

  it("renders usage time and licence state", () => {
    const { text } = renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: usageWidget(),
          tenantId: "tenant-1",
          batch: batchOf({
            total: 1,
            buckets: [],
            rows: [
              {
                id: "apple:com.example.app",
                name: "Example",
                usageSeconds: 3_600,
                usedLast30Days: 2,
                licenceStatus: "over-allocated",
                seatsOwned: 1,
                deviceCount: 3,
                usageReported: true,
              },
            ],
          }),
        }),
      ),
    );

    expect(text).toContain("1h");
    expect(text).toContain("Over-allocated");
    expect(text).toContain("Example");
  });

  it("explains the empty usage case instead of implying no usage", () => {
    const { text } = renderHtml(() =>
      withServices(() =>
        createComponent(DashboardWidgetView, {
          widget: usageWidget(),
          tenantId: "tenant-1",
          batch: batchOf({ total: 0, buckets: [], rows: [] }),
        }),
      ),
    );

    expect(text).toContain("No licensed titles or reported usage yet.");
  });
});

describe("dashboard widget enterprise injection", () => {
  it("uses a substituted dashboards client without a widget services provider", async () => {
    const queryDashboard = recorder(async (_tenantId: string, _request: DashboardQueryRequest) => ({
      total: 0,
      rows: [],
      buckets: [],
    }));
    const services = createEnterpriseServices({
      dashboards: {
        queryDashboard:
          asFake<ReturnType<typeof createDashboardsClient>["queryDashboard"]>(queryDashboard),
      },
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const container = document.createElement("div");

    document.body.append(container);
    cleanups.push(
      render(
        () =>
          createComponent(EnterpriseProvider, {
            value: services,
            get children() {
              return createComponent(QueryClientProvider, {
                client,
                get children() {
                  return createComponent(DashboardWidgetView, {
                    widget: widget(),
                    tenantId: "tenant-1",
                  });
                },
              });
            },
          }),
        container,
      ),
    );
    flush();
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 0);
    });
    flush();

    expect(queryDashboard.calls.length).toBeGreaterThan(0);
    expect(queryDashboard.calls[0]?.[0]).toBe("tenant-1");
    client.clear();
  });
});
