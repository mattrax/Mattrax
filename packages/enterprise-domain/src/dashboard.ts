import { AccountId, DashboardId, ReportId, WidgetId } from "@mattrax/crypto";
import { Option, Schema } from "effect";
import { TENANT_LOGO_MAX_LENGTH, isLogoUrl } from "./branding.js";
import { DeviceQuery } from "./deviceQuery.js";
import { LicenceComplianceStatus } from "./softwareCompliance.js";

/**
 * Widgets supported by the dashboard grid.
 *
 * `pie` renders a donut and `bar` a ranked column chart; both read the same
 * bucketed query, so a dashboard can pick the shape that reads best.
 */
export const DashboardWidgetType = Schema.Literals(["table", "pie", "bar", "stat", "markdown"]);

export type DashboardWidgetType = typeof DashboardWidgetType.Type;

/**
 * Datasets a query widget can project.
 *
 * `users` reads the tenant directory (name, email, status, source) so a
 * dashboard can report on user inventory and active/inactive users without a
 * separate report type.
 *
 * `patch` reads third-party patch compliance: rows are application/state
 * buckets with target versions and device counts, and buckets are the five
 * compliance states. It requires `applications.read`.
 *
 * `usage` reads application usage and licence compliance: rows are installed
 * or used applications with their matched licence status, seats and active
 * seconds, so one dataset covers top apps by usage, unused titles and
 * over-allocated licences. It requires `applications.read` and ignores the
 * device query.
 */
export const DashboardDataset = Schema.Literals([
  "devices",
  "software",
  "users",
  "usage",
  "patch",
]);

export type DashboardDataset = typeof DashboardDataset.Type;

/** Status filter for the user-inventory dataset. */
export const DashboardUserStatus = Schema.Literals(["active", "disabled"]);

export type DashboardUserStatus = typeof DashboardUserStatus.Type;

export const DashboardUserFilter = Schema.Struct({
  status: Schema.optional(DashboardUserStatus),
  source: Schema.optional(Schema.Literals(["manual", "entra", "google", "asm", "scim"])),
});

export type DashboardUserFilter = typeof DashboardUserFilter.Type;

/**
 * One widget's cell in the twelve-column dashboard grid. The API normalises
 * stored widgets to integers, and the browser resolves drags against the same
 * shape.
 */
export const WidgetLayout = Schema.Struct({
  x: Schema.Number,
  y: Schema.Number,
  w: Schema.Number,
  h: Schema.Number,
});

export type WidgetLayout = typeof WidgetLayout.Type;

/**
 * Markdown widget configuration.
 *
 * The variants below name the fields each widget type reads. They are the
 * authoritative shapes: the backend normaliser returns one of them and the
 * browser derives its typed view from the same definitions.
 */
export const DashboardMarkdownConfig = Schema.Struct({ markdown: Schema.String });

export type DashboardMarkdownConfig = typeof DashboardMarkdownConfig.Type;

export const DashboardStatConfig = Schema.Struct({
  dataset: DashboardDataset,
  query: DeviceQuery,
  userFilter: Schema.optional(DashboardUserFilter),
  licenceStatus: Schema.optional(LicenceComplianceStatus),
  label: Schema.optional(Schema.String),
});

export type DashboardStatConfig = typeof DashboardStatConfig.Type;

export const DashboardPieConfig = Schema.Struct({
  dataset: DashboardDataset,
  query: DeviceQuery,
  userFilter: Schema.optional(DashboardUserFilter),
  licenceStatus: Schema.optional(LicenceComplianceStatus),
  dimension: Schema.String,
});

export type DashboardPieConfig = typeof DashboardPieConfig.Type;

export const DashboardTableConfig = Schema.Struct({
  dataset: DashboardDataset,
  query: DeviceQuery,
  userFilter: Schema.optional(DashboardUserFilter),
  licenceStatus: Schema.optional(LicenceComplianceStatus),
  columns: Schema.optional(Schema.Array(Schema.String)),
  limit: Schema.optional(Schema.Number),
});

export type DashboardTableConfig = typeof DashboardTableConfig.Type;

/**
 * A normalised widget configuration, as the backend writes it. The widget's
 * `type` selects the variant, so this is a plain union rather than a decode
 * target: the wire schema keeps every optional field so a stored config always
 * round-trips.
 */
export type NormalizedDashboardWidgetConfig =
  | DashboardMarkdownConfig
  | DashboardStatConfig
  | DashboardPieConfig
  | DashboardTableConfig;

/**
 * Widget configuration on the wire. Every variant's fields are optional here
 * because the union of variants is not self-describing: the config does not
 * carry the widget `type`, so a strict union decode would be order-dependent.
 * The widget type decides which fields apply, and the backend normalises the
 * result to {@link NormalizedDashboardWidgetConfig}.
 */
export type DashboardWidgetConfig = {
  readonly dataset?: DashboardDataset;
  readonly query?: DeviceQuery;
  readonly userFilter?: DashboardUserFilter;
  /** Narrow the `usage` dataset to one licence compliance status. */
  readonly licenceStatus?: typeof LicenceComplianceStatus.Type;
  readonly dimension?: string;
  readonly columns?: ReadonlyArray<string>;
  readonly limit?: number;
  readonly label?: string;
  readonly markdown?: string;
};

// SAFETY: `Schema.Struct` for this field set produces exactly the declared
// shape. The annotations keep the HTTP API group's emitted type under the
// compiler's declaration-size limit.
export const DashboardWidgetConfig: Schema.Codec<DashboardWidgetConfig> = Schema.Struct({
  dataset: Schema.optional(DashboardDataset),
  query: Schema.optional(DeviceQuery),
  userFilter: Schema.optional(DashboardUserFilter),
  licenceStatus: Schema.optional(LicenceComplianceStatus),
  dimension: Schema.optional(Schema.String),
  columns: Schema.optional(Schema.Array(Schema.String)),
  limit: Schema.optional(Schema.Number),
  label: Schema.optional(Schema.String),
  markdown: Schema.optional(Schema.String),
});

export type DashboardWidget = {
  readonly id: WidgetId;
  readonly type: DashboardWidgetType;
  readonly title: string;
  readonly config: DashboardWidgetConfig;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  readonly createdAt: string;
  readonly updatedAt: string;
};

type DashboardWidgetEncoded = Omit<DashboardWidget, "id"> & { readonly id: string };

export const DashboardWidget: Schema.Codec<DashboardWidget, DashboardWidgetEncoded> = Schema.Struct(
  {
    id: WidgetId.schema,
    type: DashboardWidgetType,
    title: Schema.String,
    config: DashboardWidgetConfig,
    ...WidgetLayout.fields,
    createdAt: Schema.String,
    updatedAt: Schema.String,
  },
);

/** Built-in artwork a dashboard can use in the sidebar and gallery. */
export const DashboardIconPreset = Schema.Literals(["devices", "it", "school", "business"]);

export type DashboardIconPreset = typeof DashboardIconPreset.Type;

/**
 * A custom dashboard icon shares the tenant logo budget: it is an inline data
 * URL or an ordinary image URL, never executable markup.
 */
export const DASHBOARD_ICON_MAX_LENGTH = TENANT_LOGO_MAX_LENGTH;

/** Why a custom dashboard icon is unacceptable, or null when it is fine. */
export const dashboardIconProblem = (value: string | null | undefined): string | null => {
  const trimmed = value?.trim();

  if (!trimmed) return null;
  if (trimmed.length > DASHBOARD_ICON_MAX_LENGTH)
    return `Icon is too large. Use an image under ${DASHBOARD_ICON_MAX_LENGTH / 1024} KB.`;
  if (!isLogoUrl(trimmed))
    return "Icon must be an http(s) URL, a data: image URL, or an absolute path";

  return null;
};

const DashboardIconUrl = Schema.String.pipe(
  Schema.check(Schema.isMaxLength(DASHBOARD_ICON_MAX_LENGTH)),
);

export const DashboardSummary = Schema.Struct({
  id: DashboardId.schema,
  name: Schema.String,
  description: Schema.optional(Schema.NullOr(Schema.String)),
  icon: Schema.optional(Schema.NullOr(DashboardIconPreset)),
  iconUrl: Schema.optional(Schema.NullOr(Schema.String)),
  isDefault: Schema.Boolean,
  widgetCount: Schema.Number,
  /**
   * The first few widgets in layout order, used to draw a live gallery preview.
   * The detail endpoint keeps the full list in `widgets`.
   */
  previewWidgets: Schema.optional(Schema.Array(DashboardWidget)),
  /**
   * Full widgets for the dashboard the overview opens by default. Returning
   * them with the list lets the overview render its grid without a second
   * round trip; the gallery and other rows omit the field.
   */
  widgets: Schema.optional(Schema.Array(DashboardWidget)),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type DashboardSummary = typeof DashboardSummary.Type;

export const Dashboard = Schema.Struct({
  ...DashboardSummary.fields,
  widgets: Schema.Array(DashboardWidget),
});

export type Dashboard = typeof Dashboard.Type;

export const DashboardListResponse = Schema.Struct({
  dashboards: Schema.Array(DashboardSummary),
});

export type DashboardListResponse = typeof DashboardListResponse.Type;

export const CreateDashboardRequest = Schema.Struct({
  name: Schema.String,
  description: Schema.optional(Schema.NullOr(Schema.String)),
  icon: Schema.optional(Schema.NullOr(DashboardIconPreset)),
  iconUrl: Schema.optional(Schema.NullOr(DashboardIconUrl)),
  /** Seed a new dashboard with the default overview widgets. */
  template: Schema.optional(Schema.Literal("overview")),
});

export type CreateDashboardRequest = typeof CreateDashboardRequest.Type;

/** Every field is optional; only the supplied fields are written. */
export const PatchDashboardRequest = Schema.Struct({
  name: Schema.optional(Schema.String),
  description: Schema.optional(Schema.NullOr(Schema.String)),
  icon: Schema.optional(Schema.NullOr(DashboardIconPreset)),
  iconUrl: Schema.optional(Schema.NullOr(DashboardIconUrl)),
  isDefault: Schema.optional(Schema.Boolean),
});

export type PatchDashboardRequest = typeof PatchDashboardRequest.Type;

export const CreateDashboardWidgetRequest = Schema.Struct({
  type: DashboardWidgetType,
  title: Schema.String,
  config: DashboardWidgetConfig,
  x: Schema.optional(Schema.Number),
  y: Schema.optional(Schema.Number),
  w: Schema.optional(Schema.Number),
  h: Schema.optional(Schema.Number),
});

export type CreateDashboardWidgetRequest = typeof CreateDashboardWidgetRequest.Type;

/**
 * Partial widget update. Layout fields can be sent by the drag/resize path and
 * content fields by the settings form, so two administrators editing different
 * widgets (or different properties) do not overwrite each other.
 */
export const PatchDashboardWidgetRequest = Schema.Struct({
  type: Schema.optional(DashboardWidgetType),
  title: Schema.optional(Schema.String),
  config: Schema.optional(DashboardWidgetConfig),
  x: Schema.optional(Schema.Number),
  y: Schema.optional(Schema.Number),
  w: Schema.optional(Schema.Number),
  h: Schema.optional(Schema.Number),
});

export type PatchDashboardWidgetRequest = typeof PatchDashboardWidgetRequest.Type;

/**
 * A single drag can displace many widgets. The change set is bounded so one
 * request cannot carry an unbounded list; the handler writes it in one
 * statement regardless of how many entries arrive.
 */
export const DASHBOARD_LAYOUT_MAX_CHANGES = 200;

export const DashboardLayoutRequest = Schema.Struct({
  widgets: Schema.Array(
    Schema.Struct({
      id: WidgetId.schema,
      x: Schema.optional(Schema.Number),
      y: Schema.optional(Schema.Number),
      w: Schema.optional(Schema.Number),
      h: Schema.optional(Schema.Number),
    }),
  ).check(Schema.isMaxLength(DASHBOARD_LAYOUT_MAX_CHANGES)),
});

export type DashboardLayoutRequest = typeof DashboardLayoutRequest.Type;

export const DashboardQueryRequest = Schema.Struct({
  dataset: DashboardDataset,
  /**
   * Device filter. Applies to the `devices` dataset and narrows the devices
   * whose installed software is projected for `software`. The `users` dataset
   * ignores it in favour of `userFilter`, and every widget still sends
   * `{ all: [] }` so old clients stay valid.
   */
  query: DeviceQuery,
  /** Directory filter for the `users` dataset. */
  userFilter: Schema.optional(DashboardUserFilter),
  /** Narrow the `usage` dataset to one licence compliance status. */
  licenceStatus: Schema.optional(LicenceComplianceStatus),
  /** Bucket dimension for pie widgets. */
  groupBy: Schema.optional(Schema.String),
  limit: Schema.optional(Schema.Number),
  /**
   * Stat widgets only need the total. The backend may then skip work that is
   * only used to project or bucket rows (for example application inventory).
   * `rows` and `buckets` are empty in the response.
   */
  countOnly: Schema.optional(Schema.Boolean),
});

export type DashboardQueryRequest = typeof DashboardQueryRequest.Type;

/**
 * One normalised row. Device and software projections share the row shape so
 * table widgets can render either without knowing the dataset.
 */
export const DashboardQueryRow = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  platform: Schema.optional(Schema.NullOr(Schema.String)),
  osVersion: Schema.optional(Schema.NullOr(Schema.String)),
  model: Schema.optional(Schema.NullOr(Schema.String)),
  serial: Schema.optional(Schema.NullOr(Schema.String)),
  status: Schema.optional(Schema.NullOr(Schema.String)),
  health: Schema.optional(Schema.NullOr(Schema.String)),
  lastSeenAt: Schema.optional(Schema.NullOr(Schema.String)),
  enrolledAt: Schema.optional(Schema.NullOr(Schema.String)),
  managed: Schema.optional(Schema.NullOr(Schema.Boolean)),
  version: Schema.optional(Schema.NullOr(Schema.String)),
  bundleId: Schema.optional(Schema.NullOr(Schema.String)),
  deviceCount: Schema.optional(Schema.NullOr(Schema.Number)),
  /** Usage and licence projections. */
  usageSeconds: Schema.optional(Schema.NullOr(Schema.Number)),
  usedLast30Days: Schema.optional(Schema.NullOr(Schema.Number)),
  usedLast90Days: Schema.optional(Schema.NullOr(Schema.Number)),
  lastUsedAt: Schema.optional(Schema.NullOr(Schema.String)),
  licenceStatus: Schema.optional(Schema.NullOr(LicenceComplianceStatus)),
  seatsOwned: Schema.optional(Schema.NullOr(Schema.Number)),
  seatsAvailable: Schema.optional(Schema.NullOr(Schema.Number)),
  renewalAt: Schema.optional(Schema.NullOr(Schema.String)),
  usageReported: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** User-inventory projections. */
  email: Schema.optional(Schema.NullOr(Schema.String)),
  source: Schema.optional(Schema.NullOr(Schema.String)),
});

export type DashboardQueryRow = typeof DashboardQueryRow.Type;

export const DashboardQueryBucket = Schema.Struct({
  label: Schema.String,
  value: Schema.Number,
});

export type DashboardQueryBucket = typeof DashboardQueryBucket.Type;

export const DashboardQueryResponse = Schema.Struct({
  total: Schema.Number,
  rows: Schema.Array(DashboardQueryRow),
  buckets: Schema.Array(DashboardQueryBucket),
});

export type DashboardQueryResponse = typeof DashboardQueryResponse.Type;

/**
 * Several widget queries in one request.
 *
 * A dashboard renders several independent widgets, and each one previously
 * fetched its own devices, health and (for tables) application inventory. The
 * batch endpoint evaluates them against one snapshot of the tenant, so the
 * device read happens once per page instead of once per widget.
 */
export const DashboardQueryBatchRequest = Schema.Struct({
  queries: Schema.Array(DashboardQueryRequest).check(Schema.isMaxLength(24)),
});

export type DashboardQueryBatchRequest = typeof DashboardQueryBatchRequest.Type;

export const DashboardQueryBatchResponse = Schema.Struct({
  results: Schema.Array(DashboardQueryResponse),
});

export type DashboardQueryBatchResponse = typeof DashboardQueryBatchResponse.Type;

/** Fallback dashboard used when a tenant has not created one yet. */
export const defaultOverviewWidgets = (): ReadonlyArray<{
  type: DashboardWidgetType;
  title: string;
  config: DashboardWidgetConfig;
  x: number;
  y: number;
  w: number;
  h: number;
}> => [
  {
    type: "stat",
    title: "Managed devices",
    config: { dataset: "devices", query: { all: [] }, label: "devices" },
    x: 0,
    y: 0,
    w: 3,
    h: 2,
  },
  {
    type: "stat",
    title: "Devices needing attention",
    config: {
      dataset: "devices",
      query: { all: [{ field: "health", op: "eq", value: "attention" }] },
      label: "need attention",
    },
    x: 3,
    y: 0,
    w: 3,
    h: 2,
  },
  {
    type: "stat",
    title: "Critical devices",
    config: {
      dataset: "devices",
      query: { all: [{ field: "health", op: "eq", value: "critical" }] },
      label: "critical",
    },
    x: 6,
    y: 0,
    w: 3,
    h: 2,
  },
  {
    type: "stat",
    title: "Stale devices",
    config: {
      dataset: "devices",
      query: { all: [{ field: "health", op: "eq", value: "stale" }] },
      label: "stale",
    },
    x: 9,
    y: 0,
    w: 3,
    h: 2,
  },
  {
    type: "pie",
    title: "Fleet by platform",
    config: {
      dataset: "devices",
      query: { all: [] },
      dimension: "platform",
    },
    x: 0,
    y: 2,
    w: 6,
    h: 5,
  },
  {
    type: "table",
    title: "Attention queue",
    config: {
      dataset: "devices",
      query: { all: [{ field: "health", op: "eq", value: "attention" }] },
      columns: ["name", "platform", "osVersion", "status", "lastSeenAt"],
      limit: 10,
    },
    x: 6,
    y: 2,
    w: 6,
    h: 5,
  },
  {
    type: "markdown",
    title: "Welcome",
    config: {
      markdown:
        "## Your fleet at a glance\n\nThis dashboard is shared with everyone in the tenant. Add widgets, resize the grid, or write team notes and links from the dashboard editor.",
    },
    x: 0,
    y: 7,
    w: 12,
    h: 3,
  },
];

/** How often a report digest is generated. Weekly is Monday, monthly is the 1st. */
export const DashboardReportFrequency = Schema.Literals(["daily", "weekly", "monthly"]);

export type DashboardReportFrequency = typeof DashboardReportFrequency.Type;

/** What a report is rendered as. The emailed attachment has the same format. */
export const DashboardReportFormat = Schema.Literals(["csv", "pdf"]);

export type DashboardReportFormat = typeof DashboardReportFormat.Type;

export const DashboardReportRunStatus = Schema.Literals(["pending", "sending", "queued", "failed"]);

export type DashboardReportRunStatus = typeof DashboardReportRunStatus.Type;

/** At most this many addresses may receive one report. */
export const DASHBOARD_REPORT_MAX_RECIPIENTS = 20;

/** Bounds the settings panel and the number of work items one dashboard adds. */
export const DASHBOARD_REPORTS_PER_DASHBOARD = 20;

/**
 * Tenant members are stored by account id so a renamed address follows the
 * account. They are re-resolved against the tenant on every send; an external
 * address is stored verbatim and only owners/admins may add one.
 */
export const DashboardReportRecipients = Schema.Struct({
  memberAccountIds: Schema.Array(AccountId.schema).check(
    Schema.isMaxLength(DASHBOARD_REPORT_MAX_RECIPIENTS),
  ),
  emails: Schema.Array(Schema.String).check(Schema.isMaxLength(DASHBOARD_REPORT_MAX_RECIPIENTS)),
});

export type DashboardReportRecipients = typeof DashboardReportRecipients.Type;

const ReportHour = Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: 23 }));

export const CreateDashboardReportRequest = Schema.Struct({
  name: Schema.String,
  frequency: DashboardReportFrequency,
  /** UTC hour, 0–23. */
  hourUtc: Schema.optional(ReportHour),
  format: DashboardReportFormat,
  recipients: DashboardReportRecipients,
  enabled: Schema.optional(Schema.Boolean),
});

export type CreateDashboardReportRequest = typeof CreateDashboardReportRequest.Type;

export const PatchDashboardReportRequest = Schema.Struct({
  name: Schema.optional(Schema.String),
  frequency: Schema.optional(DashboardReportFrequency),
  hourUtc: Schema.optional(ReportHour),
  format: Schema.optional(DashboardReportFormat),
  recipients: Schema.optional(DashboardReportRecipients),
  enabled: Schema.optional(Schema.Boolean),
});

export type PatchDashboardReportRequest = typeof PatchDashboardReportRequest.Type;

export const DashboardReport = Schema.Struct({
  id: ReportId.schema,
  dashboardId: DashboardId.schema,
  name: Schema.String,
  frequency: DashboardReportFrequency,
  hourUtc: Schema.Number,
  format: DashboardReportFormat,
  enabled: Schema.Boolean,
  recipients: DashboardReportRecipients,
  lastPeriod: Schema.NullOr(Schema.String),
  lastRunAt: Schema.NullOr(Schema.String),
  nextRunAt: Schema.NullOr(Schema.String),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type DashboardReport = typeof DashboardReport.Type;

export const DashboardReportListResponse = Schema.Struct({
  reports: Schema.Array(DashboardReport),
});

export type DashboardReportListResponse = typeof DashboardReportListResponse.Type;

export const DashboardReportRun = Schema.Struct({
  id: ReportId.schema,
  reportId: ReportId.schema,
  reportName: Schema.String,
  format: DashboardReportFormat,
  period: Schema.String,
  status: DashboardReportRunStatus,
  attempts: Schema.Number,
  recipients: Schema.Array(Schema.String),
  sizeBytes: Schema.Number,
  error: Schema.NullOr(Schema.String),
  startedAt: Schema.NullOr(Schema.String),
  completedAt: Schema.NullOr(Schema.String),
  createdAt: Schema.String,
});

export type DashboardReportRun = typeof DashboardReportRun.Type;

export const DashboardReportRunListResponse = Schema.Struct({
  runs: Schema.Array(DashboardReportRun),
});

export type DashboardReportRunListResponse = typeof DashboardReportRunListResponse.Type;

export const DashboardReportExportQuery = Schema.Struct({
  format: Schema.optional(DashboardReportFormat),
});

export type DashboardReportExportQuery = typeof DashboardReportExportQuery.Type;

/**
 * The query a widget sends, shared by the browser and the report renderer.
 *
 * Keeping this in the domain contract is what makes a scheduled report show
 * exactly what the dashboard shows: both paths build the same request and go
 * through the same query endpoint.
 */
export const dashboardQueryForWidget = (widget: {
  readonly type: DashboardWidgetType;
  readonly config: unknown;
}): DashboardQueryRequest => {
  const config: DashboardWidgetConfig = Option.getOrElse(
    Schema.decodeUnknownOption(DashboardWidgetConfig)(widget.config),
    () => ({}),
  );

  const countWithBreakdown = widget.type === "stat" && config.dimension !== undefined;

  return {
    dataset: config.dataset ?? "devices",
    query: config.query ?? { all: [] },
    userFilter: config.userFilter,
    ...(config.licenceStatus ? { licenceStatus: config.licenceStatus } : {}),
    groupBy: config.dimension,
    // A count with a breakdown still needs buckets, but only one projected row.
    limit: countWithBreakdown ? 1 : config.limit,
    countOnly: widget.type === "stat" && !config.dimension,
  };
};
