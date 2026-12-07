import { useLocation, useParams, useSearchParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import {
  DashboardDataset,
  DashboardWidgetConfig,
  DashboardWidgetType,
  DeviceQuery,
} from "@mattrax/enterprise-domain/client";
import { Match, Option, Schema } from "effect";
import { createEffect, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { ErrorText, Page, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import {
  DashboardWidgetBatchProvider,
  DashboardWidgetView,
  dashboardWidgetTypeLabel,
  useDashboardWidgetBatch,
} from "~/components/dashboard/widget";
import { DeviceQueryBuilder } from "~/components/dashboard/query-builder";
import DashboardEmptyState from "~/components/dashboard/empty-state";
import { Badge, Skeleton } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { toast } from "~/components/toast";
import { Button } from "@mattrax/ui";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@mattrax/ui";
import { BookOpen, GripVertical, Plus, Star, X } from "~/components/ui/app-icons";
import { Input } from "@mattrax/ui";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type { DashboardWidget } from "@mattrax/enterprise-domain/client";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { optimisticUpdate } from "~/lib/optimistic";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient as appQueryClient } from "~/lib/query-client";
import { cn } from "~/lib/utils";
import { useCan } from "~/lib/permissions";
import PinDashboardButton from "~/components/pin-dashboard-button";
import DashboardIcon from "~/components/dashboard/dashboard-icon";
import DashboardIconPicker from "~/components/dashboard/icon-picker";
import type { DashboardIconValue } from "~/components/dashboard/icon-picker";
import { routes } from "~/lib/routes";
import { removePinnedDashboard } from "~/lib/sidebar-preference";
import { resolveTenantId } from "~/lib/tenant";
import { createDashboardLayoutResolver } from "./dashboard-layout";
import type { DashboardLayout } from "./dashboard-layout";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, dashboardId } = args.params;

    if (!tenantId || !dashboardId) return;

    return preloadPageWithPermissions(args, [
      {
        permission: "dashboards.read",
        load: () =>
          appQueryClient.ensureQueryData(enterpriseQueries.dashboard(tenantId, dashboardId)),
      },
    ]);
  },
};

/**
 * Grid placement as inline custom properties.
 *
 * The class names are literals so Tailwind emits them in a production build;
 * a computed "col-span-7" never reached the scanner and collapsed every widget
 * to one cell outside the dev server.
 */
const gridPlacementClass =
  "col-start-(--widget-col-start) col-end-(--widget-col-end) row-start-(--widget-row-start) row-end-(--widget-row-end)";



type MutableJsonObject = { [key: string]: Schema.Json };

type Draft = {
  type: DashboardWidgetType;
  title: string;
  config: MutableJsonObject;
};

const decodeWidgetConfig = Schema.decodeUnknownOption(Schema.JsonObject);

const decodeDeviceQuery = Schema.decodeUnknownOption(DeviceQuery);

const decodeWidgetType = Schema.decodeUnknownOption(DashboardWidgetType);

const decodeDataset = Schema.decodeUnknownOption(DashboardDataset);

const decodeWireWidgetConfig = Schema.decodeUnknownOption(DashboardWidgetConfig);

const widgetConfig = (widget: DashboardWidget): MutableJsonObject => {
  const decoded = Option.getOrUndefined(decodeWidgetConfig(widget.config));

  return decoded === undefined ? {} : { ...decoded };
};

const isDataset = Schema.is(DashboardDataset);

/** A dashboard just created from the overview or the gallery asks us to refresh them. */
const requestsDashboardCacheRefresh = (state: unknown): boolean =>
  typeof state === "object" &&
  state !== null &&
  (state as { refreshDashboardCaches?: unknown }).refreshDashboardCaches === true;

const configString = (config: MutableJsonObject, key: string) => {
  const value = config[key];

  return Schema.is(Schema.String)(value) ? value : undefined;
};

const configColumns = (config: MutableJsonObject) => {
  const columns = config.columns;

  return Array.isArray(columns) ? columns.filter(Schema.is(Schema.String)) : [];
};

/** `all` is represented by an empty filter, not a stored literal. */
const configUserStatus = (config: MutableJsonObject) => {
  const filter = config.userFilter;

  return Schema.is(Schema.JsonObject)(filter) && Schema.is(Schema.String)(filter.status)
    ? filter.status
    : "all";
};

/** The usage dataset's licence-status filter; `all` is the absent value. */
const configLicenceStatus = (config: MutableJsonObject) =>
  Schema.is(Schema.String)(config.licenceStatus) ? config.licenceStatus : "all";

const rowHeight = 64;

const gap = 12;

const defaultConfig = (type: DashboardWidgetType) => {
  const config: MutableJsonObject = {};

  if (type === "markdown") {
    config.markdown =
      "## Team notes\n\nAdd context, links and images here.\n\n- [Mattrax docs](/docs/)\n- Status page: https://status.otbeaumont.me";

    return config;
  }

  config.dataset = "devices";
  config.query = { all: [] };

  if (type === "pie" || type === "bar") {
    config.dimension = "platform";

    return config;
  }

  if (type === "stat") {
    config.label = "devices";

    return config;
  }

  config.columns = ["name", "platform", "osVersion", "status", "health", "lastSeenAt"];
  config.limit = 10;

  return config;
};

const deviceDimensions = [
  ["platform", "Platform"],
  ["health", "Health"],
  ["status", "Status"],
  ["osVersion", "OS version"],
  ["model", "Model"],
  ["fileVault", "FileVault"],
  ["enrolledDays", "Enrollment age"],
  ["staleDays", "Check-in age"],
  ["osEdition", "OS edition"],
  ["batteryHealth", "Battery health"],
] as const;

const softwareDimensions = [
  ["managed", "Managed"],
  ["updates", "Update state"],
  ["name", "Application"],
] as const;

const deviceColumns = [
  ["name", "Name"],
  ["platform", "Platform"],
  ["osVersion", "OS"],
  ["status", "Status"],
  ["health", "Health"],
  ["lastSeenAt", "Last seen"],
  ["enrolledAt", "Enrolled"],
  ["model", "Model"],
  ["serial", "Serial"],
] as const;

const softwareColumns = [
  ["name", "Application"],
  ["version", "Version"],
  ["managed", "Managed"],
  ["deviceCount", "Devices"],
  ["bundleId", "Bundle ID"],
] as const;

const patchDimensions = [
  ["state", "Patch state"],
  ["application", "Application"],
  ["policy", "Patch policy"],
  ["platform", "Platform"],
] as const;

const patchColumns = [
  ["name", "Application"],
  ["status", "Patch state"],
  ["version", "Target version"],
  ["deviceCount", "Devices"],
  ["bundleId", "Bundle ID"],
] as const;

const userDimensions = [
  ["status", "Status"],
  ["source", "Identity provider"],
] as const;

const userColumns = [
  ["name", "Name"],
  ["email", "Email"],
  ["status", "Status"],
  ["source", "Source"],
] as const;

const usageDimensions = [
  ["licenceStatus", "Licence status"],
  ["platform", "Platform"],
  ["renewal", "Renewal date"],
] as const;

const usageColumns = [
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
] as const;

const tableColumnsFor = (dataset: DashboardDataset) =>
  Match.value(dataset).pipe(
    Match.when("software", () => ["name", "version", "managed", "deviceCount"]),
    Match.when("users", () => ["name", "email", "status", "source"]),
    Match.when("patch", () => ["name", "status", "version", "deviceCount"]),
    Match.when("usage", () => [
      "name",
      "usageSeconds",
      "usedLast30Days",
      "licenceStatus",
      "seatsOwned",
      "deviceCount",
    ]),
    Match.orElse(() => ["name", "platform", "osVersion", "status", "health", "lastSeenAt"]),
  );

const chartDimensionFor = (dataset: DashboardDataset) =>
  Match.value(dataset).pipe(
    Match.when("software", () => "managed"),
    Match.when("users", () => "status"),
    Match.when("patch", () => "state"),
    Match.when("usage", () => "licenceStatus"),
    Match.orElse(() => "platform"),
  );

const clampLayout = (
  layout: DashboardLayout,
  mode: "move" | "resize",
  dx: number,
  dy: number,
): DashboardLayout => {
  if (mode === "move")
    return {
      ...layout,
      x: Math.min(Math.max(layout.x + dx, 0), 12 - layout.w),
      y: Math.max(layout.y + dy, 0),
    };

  return {
    ...layout,
    w: Math.min(Math.max(layout.w + dx, 1), 12 - layout.x),
    h: Math.min(Math.max(layout.h + dy, 1), 24),
  };
};

/** Read secondary query data only after success so pending async values never throw during render. */
function settledQueryData<T>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined {
  return query.isSuccess ? query.data : undefined;
}

/** The widget grid's shape while the dashboard detail loads. */
function DashboardWidgetsSkeleton() {
  return (
    <div aria-busy="true">
      <p role="status" class="sr-only">
        Loading dashboard
      </p>
      <div class="grid gap-3 sm:grid-cols-2">
        <Skeleton class="h-28 rounded-lg" />
        <Skeleton class="h-28 rounded-lg" />
        <Skeleton class="h-56 rounded-lg sm:col-span-2" />
      </div>
    </div>
  );
}

export default function DashboardPage() {
  const params = useParams();
  const navigate = useNavigate();
  const location = useLocation();
  const [searchParams, setSearchParams] = useSearchParams();
  const queryClient = useQueryClient();
  const { can } = useCan();
  const writable = () => can("dashboards.write");

  const dashboard = useQuery(() =>
    enterpriseQueries.dashboard(params.tenantId, params.dashboardId),
  );

  // `?edit=1` is a request, not a grant: the dashboard only enters edit mode
  // when the role can write.
  const [editRequested, setEditRequested] = createSignal(
    untrack(() => (Array.isArray(searchParams.edit) ? searchParams.edit[0] : searchParams.edit)) ===
      "1",
  );

  const editing = () => writable() && editRequested();

  const toggleEditing = () => {
    if (!writable()) {
      setEditRequested(false);
      setSearchParams({ edit: undefined }, { replace: true });

      return;
    }

    const next = !editRequested();
    setEditRequested(next);
    setSearchParams({ edit: next ? "1" : undefined }, { replace: true });
  };

  const [layout, setLayout] = createSignal<Record<string, DashboardLayout>>({});
  const [editorOpen, setEditorOpen] = createSignal(false);
  const [editingWidget, setEditingWidget] = createSignal<DashboardWidget | null>(null);

  const [draft, setDraft] = createSignal<Draft>({
    type: "table",
    title: "New table",
    config: defaultConfig("table"),
  });

  const [formError, setFormError] = createSignal<string | null>(null);
  const [name, setName] = createSignal("");
  const [description, setDescription] = createSignal("");
  const [icon, setIcon] = createSignal<DashboardIconValue>({ icon: null, iconUrl: null });
  const [settingsError, setSettingsError] = createSignal<string | null>(null);
  const [makeDefaultError, setMakeDefaultError] = createSignal<unknown>(null);
  const [removeDashboardError, setRemoveDashboardError] = createSignal<unknown>(null);
  const [removeWidgetError, setRemoveWidgetError] = createSignal<unknown>(null);
  const [confirmDeleteDashboard, setConfirmDeleteDashboard] = createSignal(false);
  const [removeWidgetTarget, setRemoveWidgetTarget] = createSignal<DashboardWidget | null>(null);
  const [layoutError, setLayoutError] = createSignal<unknown>(null);
  const [pendingLayout, setPendingLayout] = createSignal<Array<{ id: string } & DashboardLayout>>(
    [],
  );
  let gridRef: HTMLDivElement | undefined;
  let cleanDrag: (() => void) | undefined;

  const widgets = () => settledQueryData(dashboard)?.widgets ?? [];

  const currentLayout = (widget: DashboardWidget): DashboardLayout => layout()[widget.id] ?? widget;

  // A dashboard created from the overview or the gallery is opened by an action
  // that is still settling. Refreshing those caches from that action holds the
  // router's transition open, so this page would render once and then never
  // update. Wait until this page has its data, then refresh them.
  let refreshedCreatedDashboardCaches = false;
  createEffect(
    () => ({
      data: settledQueryData(dashboard),
      refreshLists: requestsDashboardCacheRefresh(location.state),
    }),
    ({ data, refreshLists }) => {
      if (!data || !refreshLists || refreshedCreatedDashboardCaches) return;

      refreshedCreatedDashboardCaches = true;
      void Promise.all([
        queryClient.invalidateQueries({ queryKey: enterpriseKeys.dashboards(params.tenantId) }),
        queryClient.invalidateQueries({ queryKey: enterpriseKeys.overview(params.tenantId) }),
      ]);
    },
  );

  createEffect(
    () => settledQueryData(dashboard),
    (data) => {
      if (!data) return;
      setName(data.name);
      setDescription(data.description ?? "");
      setIcon({
        icon: (data.icon ?? null) as DashboardIconValue["icon"],
        iconUrl: data.iconUrl ?? null,
      });
      setLayout(
        Object.fromEntries(
          data.widgets.map((widget) => [
            widget.id,
            { x: widget.x, y: widget.y, w: widget.w, h: widget.h },
          ]),
        ),
      );
    },
  );
  onCleanup(() => cleanDrag?.());

  const invalidate = async () => {
    await Promise.all([
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.dashboard(params.tenantId, params.dashboardId),
      }),
      queryClient.invalidateQueries({ queryKey: enterpriseKeys.dashboards(params.tenantId) }),
      queryClient.invalidateQueries({ queryKey: enterpriseKeys.overview(params.tenantId) }),
      // A rename or new icon changes the pinned rail's cached label/artwork.
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.sidebarPreference(params.tenantId),
      }),
    ]);
  };

  const saveSettings = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.patchDashboard(params.tenantId, params.dashboardId, {
        name: name(),
        description: description() || null,
        icon: icon().icon,
        iconUrl: icon().iconUrl,
      }),
    onMutate: async () => {
      setSettingsError(null);

      const restore = await optimisticUpdate<{
        name: string;
        description?: string | null;
        icon?: string | null;
        iconUrl?: string | null;
      }>(queryClient, enterpriseKeys.dashboard(params.tenantId, params.dashboardId), (current) => ({
        ...current,
        name: name(),
        description: description() || null,
        icon: icon().icon,
        iconUrl: icon().iconUrl,
      }));

      return { restore };
    },
    onSuccess: () => void invalidate(),
    onError: (cause, _payload, context) => {
      context?.restore();
      setSettingsError(
        errorMessage(raisedFailure(cause), "Could not save the dashboard. Try again."),
      );
    },
  }));

  const makeDefault = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.patchDashboard(params.tenantId, params.dashboardId, { isDefault: true }),
    onMutate: async () => {
      setMakeDefaultError(null);

      const restores = await Promise.all([
        optimisticUpdate<{ isDefault?: boolean }>(
          queryClient,
          enterpriseKeys.dashboard(params.tenantId, params.dashboardId),
          (current) => ({ ...current, isDefault: true }),
        ),
        optimisticUpdate<{ dashboards: { id: string; isDefault?: boolean }[] }>(
          queryClient,
          enterpriseKeys.dashboards(params.tenantId),
          (current) => ({
            ...current,
            dashboards: current.dashboards.map((dashboard) => ({
              ...dashboard,
              isDefault: dashboard.id === params.dashboardId,
            })),
          }),
        ),
      ]);

      return { restore: () => restores.forEach((restore) => restore()) };
    },
    onSuccess: () => {
      setMakeDefaultError(null);
      void invalidate();
    },
    onError: (cause, _payload, context) => {
      context?.restore();
      setMakeDefaultError(cause);
    },
  }));

  const removeDashboard = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteDashboard(params.tenantId, params.dashboardId),
    onMutate: async () => {
      setRemoveDashboardError(null);

      const restore = await optimisticUpdate<{ dashboards: { id: string }[] }>(
        queryClient,
        enterpriseKeys.dashboards(params.tenantId),
        (current) => ({
          ...current,
          dashboards: current.dashboards.filter((dashboard) => dashboard.id !== params.dashboardId),
        }),
      );

      navigate(`/t/${params.tenantId}/dashboards`, { replace: true });

      return { restore };
    },
    onSuccess: async () => {
      setRemoveDashboardError(null);
      const saved = await removePinnedDashboard(
        resolveTenantId(params.tenantId ?? "") ?? params.tenantId ?? "",
        params.dashboardId!,
      );

      if (!saved)
        toast.error("Could not remove the dashboard from the sidebar", {
          description: "It may stay pinned until the page reloads.",
        });

      await Promise.all([
        queryClient.invalidateQueries({ queryKey: enterpriseKeys.dashboards(params.tenantId) }),
        queryClient.invalidateQueries({ queryKey: enterpriseKeys.overview(params.tenantId) }),
        queryClient.invalidateQueries({
          queryKey: enterpriseKeys.sidebarPreference(params.tenantId),
        }),
      ]);
    },
    onError: (cause, _payload, context) => {
      context?.restore();
      setRemoveDashboardError(cause);
      toast.error("Could not delete the dashboard", {
        description: errorMessage(raisedFailure(cause), "Try again in a moment."),
      });
    },
  }));

  const saveWidget = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async () => {
      const value = draft();
      const title = value.title.trim();

      if (!title) throw new Error("Give the widget a title");

      const config = { ...value.config };

      if (value.type !== "markdown" && config.dataset !== "users")
        config.query = value.config.query ?? { all: [] };

      if (value.type === "markdown" && !String(config.markdown ?? "").trim())
        throw new Error("Write some markdown first");

      const columns = Array.isArray(config.columns) ? config.columns : [];

      if (value.type === "table" && columns.length === 0)
        throw new Error("Choose at least one column");

      if ((value.type === "pie" || value.type === "bar") && !config.dimension)
        throw new Error("Choose a chart dimension");

      // The editor edits the config as JSON; decode it once so the request
      // carries the wire shape rather than an unchecked cast.
      const wireConfig = Option.getOrUndefined(decodeWireWidgetConfig(config));

      if (!wireConfig) throw new Error("That widget configuration is not valid");
      const existing = editingWidget();

      if (existing)
        return enterprise.patchDashboardWidget(params.tenantId, params.dashboardId, existing.id, {
          type: value.type,
          title,
          config: wireConfig,
        });
      const nextY = widgets().reduce((bottom, widget) => Math.max(bottom, widget.y + widget.h), 0);

      return enterprise.createDashboardWidget(params.tenantId, params.dashboardId, {
        type: value.type,
        title,
        config: wireConfig,
        x: 0,
        y: nextY,
        w: 6,
        h: 4,
      });
    },
    onMutate: async () => {
      const existing = editingWidget();

      // A new widget's id is assigned by the server, so only an edit can be
      // painted from the form. Both paths close the dialog on submit.
      if (!existing) {
        setEditorOpen(false);

        return;
      }

      const value = draft();
      const title = value.title.trim();

      if (!title) return;

      const config = { ...value.config };

      if (value.type !== "markdown" && config.dataset !== "users")
        config.query = value.config.query ?? { all: [] };

      const restore = await optimisticUpdate<{ widgets: DashboardWidget[] }>(
        queryClient,
        enterpriseKeys.dashboard(params.tenantId, params.dashboardId),
        (current) => ({
          ...current,
          widgets: current.widgets.map((widget) =>
            widget.id === existing.id ? { ...widget, type: value.type, title, config } : widget,
          ),
        }),
      );

      setEditorOpen(false);

      return { restore };
    },
    onSuccess: () => {
      setFormError(null);
      void invalidate();
    },
    onError: (cause, _payload, context) => {
      context?.restore();
      setEditorOpen(true);
      setFormError(errorMessage(cause, "Could not save the widget. Try again."));
    },
  }));

  const removeWidget = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (widget: DashboardWidget) =>
      enterprise.deleteDashboardWidget(params.tenantId, params.dashboardId, widget.id),
    onMutate: async (widget) => {
      setRemoveWidgetError(null);

      const restore = await optimisticUpdate<{ widgets: DashboardWidget[] }>(
        queryClient,
        enterpriseKeys.dashboard(params.tenantId, params.dashboardId),
        (current) => ({
          ...current,
          widgets: current.widgets.filter((candidate) => candidate.id !== widget.id),
        }),
      );

      setRemoveWidgetTarget(null);

      return { restore };
    },
    onSuccess: () => {
      setRemoveWidgetError(null);
      void invalidate();
    },
    onError: (cause, _widget, context) => {
      context?.restore();
      setRemoveWidgetError(cause);
    },
  }));

  const saveLayout = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (widgets: Array<{ id: string } & DashboardLayout>) =>
      enterprise.patchDashboardLayout(params.tenantId, params.dashboardId, widgets),
    onMutate: (widgets) => {
      setLayoutError(null);
      setPendingLayout(widgets);
    },
    onSuccess: () => {
      setLayoutError(null);
      setPendingLayout([]);
    },
    onError: (cause) => setLayoutError(cause),
  }));

  const defaultTitles: Record<DashboardWidgetType, string> = {
    table: "New table",
    pie: "New donut chart",
    bar: "New bar chart",
    stat: "New count",
    markdown: "New note",
  };

  const openCreate = () => {
    setEditingWidget(null);
    setDraft({ type: "table", title: defaultTitles.table, config: defaultConfig("table") });
    setFormError(null);
    setEditorOpen(true);
  };

  const openEdit = (widget: DashboardWidget) => {
    setEditingWidget(widget);
    setDraft({
      type: widget.type,
      title: widget.title,
      config: widgetConfig(widget),
    });
    setFormError(null);
    setEditorOpen(true);
  };

  const changeType = (type: DashboardWidgetType) => {
    setDraft((value) => ({
      type,
      // Only replace a title we generated; a typed title is the person's own.
      title: Object.values(defaultTitles).includes(value.title) ? defaultTitles[type] : value.title,
      config: defaultConfig(type),
    }));
  };

  const startDrag = (event: PointerEvent, widget: DashboardWidget, mode: "move" | "resize") => {
    if (!editing() || !gridRef || window.matchMedia("(max-width: 900px)").matches) return;
    event.preventDefault();
    event.stopPropagation();
    cleanDrag?.();
    const rect = gridRef.getBoundingClientRect();
    const column = (rect.width - gap * 11) / 12 + gap;
    const row = rowHeight + gap;
    const before = { ...layout() };
    const origin = { ...currentLayout(widget) };
    const resolve = createDashboardLayoutResolver(before, widget.id);
    const startX = event.clientX;
    const startY = event.clientY;
    let latest = before;
    let frame: number | undefined;
    let queued: DashboardLayout | undefined;

    const commit = () => {
      frame = undefined;
      const next = queued;
      queued = undefined;

      if (!next) return;
      if (
        next.x === latest[widget.id]!.x &&
        next.y === latest[widget.id]!.y &&
        next.w === latest[widget.id]!.w &&
        next.h === latest[widget.id]!.h
      )
        return;

      latest = resolve(next);
      setLayout(latest);
    };

    const move = (pointer: PointerEvent) => {
      const dx = Math.round((pointer.clientX - startX) / column);
      const dy = Math.round((pointer.clientY - startY) / row);
      queued = clampLayout(origin, mode, dx, dy);

      // Coalesce pointer events into one resolver run and render per frame.
      if (frame === undefined) frame = window.requestAnimationFrame(commit);
    };

    const up = () => {
      // Persist the final pointer position even when it arrived after the last
      // animation frame.
      if (frame !== undefined) window.cancelAnimationFrame(frame);
      commit();
      cleanDrag?.();

      const changed = Object.entries(latest).filter(([id, position]) => {
        const previous = before[id];

        return (
          !previous ||
          previous.x !== position.x ||
          previous.y !== position.y ||
          previous.w !== position.w ||
          previous.h !== position.h
        );
      });

      if (changed.length > 0)
        saveLayout.mutate(changed.map(([id, position]) => ({ id, ...position })));
    };

    cleanDrag = () => {
      if (frame !== undefined) window.cancelAnimationFrame(frame);
      frame = undefined;
      queued = undefined;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      cleanDrag = undefined;
    };

    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const dataset = (): DashboardDataset => {
    const value = draft().config.dataset;

    return isDataset(value) ? value : "devices";
  };

  const dimensionOptions = () =>
    Match.value(dataset()).pipe(
      Match.when("software", () => softwareDimensions),
      Match.when("users", () => userDimensions),
      Match.when("patch", () => patchDimensions),
      Match.when("usage", () => usageDimensions),
      Match.orElse(() => deviceDimensions),
    );

  const columnOptions = () =>
    Match.value(dataset()).pipe(
      Match.when("software", () => softwareColumns),
      Match.when("users", () => userColumns),
      Match.when("patch", () => patchColumns),
      Match.when("usage", () => usageColumns),
      Match.orElse(() => deviceColumns),
    );

  const toggleColumn = (id: string) => {
    setDraft((value) => {
      const columns = configColumns(value.config);

      return {
        ...value,
        config: {
          ...value.config,
          columns: columns.includes(id)
            ? columns.filter((column) => column !== id)
            : [...columns, id],
        },
      };
    });
  };

  return (
    <Page>
      <QueryError error={dashboard.error} onRetry={() => void dashboard.refetch()} />

      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="min-w-0">
          <a
            href={`/t/${params.tenantId}/dashboards`}
            class="text-xs text-muted-foreground transition-colors duration-150 ease-swift hover:text-foreground"
          >
            ← Dashboards
          </a>
          <div class="mt-1 flex flex-wrap items-center gap-2">
            <DashboardIcon
              icon={settledQueryData(dashboard)?.icon}
              iconUrl={settledQueryData(dashboard)?.iconUrl}
              class="size-4 text-muted-foreground"
            />
            <h1 class="truncate text-lg font-semibold tracking-tight">
              {settledQueryData(dashboard)?.name ?? "Dashboard"}
            </h1>
            <Show when={settledQueryData(dashboard)?.isDefault}>
              <Badge variant="secondary">
                <Star class="size-3" />
                Overview
              </Badge>
            </Show>
          </div>
          <p class="mt-1 max-w-2xl text-xs text-muted-foreground">
            {settledQueryData(dashboard)?.description?.trim() ||
              "A shared view of your fleet. Widgets run live queries and can be arranged on the grid."}
          </p>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <Show when={settledQueryData(dashboard)}>
            <Button
              as="a"
              href={routes.tenant(params.tenantId).dashboardReports(params.dashboardId!)}
              size="sm"
              variant="outline"
            >
              <BookOpen class="size-3.5" />
              Reports
            </Button>
          </Show>
          <Show when={settledQueryData(dashboard)}>
            {(current) => (
              <PinDashboardButton
                tenantId={resolveTenantId(params.tenantId) ?? params.tenantId ?? ""}
                dashboardId={current().id}
                name={current().name}
                icon={current().icon}
                iconUrl={current().iconUrl}
                size="sm"
              />
            )}
          </Show>
          <Show when={writable() && !settledQueryData(dashboard)?.isDefault}>
            <Button
              size="sm"
              variant="outline"
              disabled={makeDefault.isPending}
              onClick={() => makeDefault.mutate()}
            >
              Set as Overview
            </Button>
          </Show>
          <Show when={writable()}>
            <Show when={editing()}>
              <Button size="sm" variant="outline" onClick={openCreate}>
                <Plus class="size-3.5" />
                Add widget
              </Button>
            </Show>
            <Button size="sm" variant={editing() ? "default" : "outline"} onClick={toggleEditing}>
              {editing() ? "Done editing" : "Edit dashboard"}
            </Button>
          </Show>
        </div>
      </div>

      <Show when={makeDefaultError() || removeDashboardError()}>
        <div class="space-y-2">
          <ErrorText error={makeDefaultError()} />
          <ErrorText error={removeDashboardError()} />
        </div>
      </Show>

      <Show when={editing()}>
        <div class="rounded-lg border border-border bg-card px-2.5 py-2">
          <div class="flex flex-wrap items-center gap-1.5">
            <Input
              aria-label="Dashboard name"
              value={name()}
              onInput={(event) => setName(event.currentTarget.value)}
              class="h-7 min-w-40 flex-1"
            />
            <Input
              aria-label="Dashboard description"
              value={description()}
              onInput={(event) => setDescription(event.currentTarget.value)}
              class="h-7 min-w-56 flex-1"
              placeholder="What this dashboard is for"
            />
            <Button
              size="xs"
              disabled={saveSettings.isPending || !name().trim()}
              onClick={() => saveSettings.mutate()}
            >
              {saveSettings.isPending ? "Saving…" : "Save details"}
            </Button>
            <span class="hidden text-xs text-muted-foreground sm:inline">
              Drag to move · corner to resize
            </span>
            <Button
              size="xs"
              variant="ghost"
              class="ml-auto"
              disabled={removeDashboard.isPending}
              onClick={() => setConfirmDeleteDashboard(true)}
            >
              Delete dashboard
            </Button>
          </div>
          <div class="mt-2 border-t border-border/70 pt-2">
            <DashboardIconPicker
              value={icon()}
              disabled={saveSettings.isPending}
              onChange={setIcon}
            />
          </div>
          <Show when={settingsError()}>
            <p role="alert" class="mt-1.5 text-xs text-destructive">
              {settingsError()}
            </p>
          </Show>
        </div>
      </Show>

      <Show when={removeWidgetError()}>
        <ErrorText error={removeWidgetError()} />
      </Show>

      <Show when={layoutError()}>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <ErrorText error={layoutError()} />
          <Button
            size="xs"
            variant="outline"
            disabled={saveLayout.isPending || pendingLayout().length === 0}
            onClick={() => saveLayout.mutate(pendingLayout())}
          >
            {saveLayout.isPending ? "Retrying…" : "Try again"}
          </Button>
        </div>
      </Show>

      <Show
        when={settledQueryData(dashboard) && widgets().length > 0}
        fallback={
          <Show
            when={settledQueryData(dashboard)}
            fallback={
              <Show when={dashboard.isPending}>
                <DashboardWidgetsSkeleton />
              </Show>
            }
          >
            <DashboardEmptyState writable={writable()} onAdd={openCreate} />
          </Show>
        }
      >
        <DashboardWidgetBatchProvider widgets={widgets()} tenantId={params.tenantId!}>
          <div
            ref={(element) => {
              gridRef = element;
            }}
            class="dashboard-grid"
          >
            <For each={widgets()}>
              {(widget) => {
                const position = () => currentLayout(widget);
                const batchFor = useDashboardWidgetBatch();

                return (
                  <article
                    class={cn(
                      "dashboard-widget group relative flex min-h-0 flex-col rounded-lg border border-border bg-card p-3 shadow-card transition duration-150 ease-swift",
                      gridPlacementClass,
                      `dashboard-widget-${widget.type}`,
                      editing() && "hover:border-border-strong",
                    )}
                    style={{
                      "--widget-col-start": position().x + 1,
                      "--widget-col-end": position().x + position().w + 1,
                      "--widget-row-start": position().y + 1,
                      "--widget-row-end": position().y + position().h + 1,
                    }}
                  >
                    <header class="flex min-w-0 items-start gap-1.5 px-0.5 pb-2">
                      <Show when={editing()}>
                        <span class="dashboard-drag-handle flex">
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label={`Move ${widget.title}`}
                            class="-ml-1 mt-0.5 cursor-grab touch-none active:cursor-grabbing"
                            onPointerDown={(event: PointerEvent) =>
                              startDrag(event, widget, "move")
                            }
                          >
                            <GripVertical class="size-3.5" />
                          </Button>
                        </span>
                      </Show>
                      <div class="min-w-0 flex-1">
                        <h2 class="truncate text-xs font-medium text-foreground">{widget.title}</h2>
                        <p class="truncate text-xs capitalize text-muted-foreground">
                          {widget.type === "markdown"
                            ? "Markdown"
                            : `${dashboardWidgetTypeLabel(widget.type)} · ${String(widgetConfig(widget).dataset ?? "devices")}`}
                        </p>
                      </div>
                      <Show when={editing()}>
                        <div class="flex shrink-0 items-center gap-1">
                          <Button
                            size="xs"
                            variant="ghost"
                            class="min-h-9 sm:min-h-0"
                            onClick={() => openEdit(widget)}
                          >
                            Edit
                          </Button>
                          <Button
                            size="xs"
                            variant="ghost"
                            aria-label={`Remove ${widget.title}`}
                            class="min-h-9 min-w-9 sm:min-h-0 sm:min-w-0"
                            disabled={removeWidget.isPending}
                            onClick={() => setRemoveWidgetTarget(widget)}
                          >
                            <X class="size-3" />
                          </Button>
                        </div>
                      </Show>
                    </header>
                    <div class="min-h-0 flex-1 overflow-hidden">
                      <DashboardWidgetView
                        widget={widget}
                        tenantId={params.tenantId!}
                        batch={batchFor?.(widget)}
                      />
                    </div>
                    <Show when={editing()}>
                      <span class="dashboard-resize-handle">
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-xs"
                          aria-label={`Resize ${widget.title}`}
                          class="absolute bottom-1 right-1 cursor-nwse-resize touch-none"
                          onPointerDown={(event: PointerEvent) =>
                            startDrag(event, widget, "resize")
                          }
                        />
                      </span>
                    </Show>
                  </article>
                );
              }}
            </For>
          </div>
        </DashboardWidgetBatchProvider>
      </Show>

      <Dialog open={editorOpen()} onOpenChange={setEditorOpen}>
        <DialogContent class="max-w-2xl">
          <DialogHeader>
            <DialogTitle>{editingWidget() ? "Edit widget" : "Add widget"}</DialogTitle>
            <DialogDescription>
              Widgets run live queries against this tenant, so everyone sees current data.
            </DialogDescription>
          </DialogHeader>
          <div class="space-y-3">
            <div class="grid gap-2 sm:grid-cols-2">
              <label>
                <span class="mb-1 block text-xs font-medium text-muted-foreground">Type</span>
                <select
                  class="h-8 w-full rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                  value={draft().type}
                  onChange={(event) => {
                    const type = Option.getOrUndefined(decodeWidgetType(event.currentTarget.value));

                    if (type !== undefined) changeType(type);
                  }}
                >
                  <option value="table">Table</option>
                  <option value="pie">Donut chart</option>
                  <option value="bar">Bar chart</option>
                  <option value="stat">Count</option>
                  <option value="markdown">Markdown</option>
                </select>
              </label>
              <label>
                <span class="mb-1 block text-xs font-medium text-muted-foreground">Title</span>
                <Input
                  class="h-8"
                  value={draft().title}
                  onInput={(event) =>
                    setDraft((value) => ({ ...value, title: event.currentTarget.value }))
                  }
                />
              </label>
            </div>

            <Show when={draft().type === "markdown"}>
              <label class="block">
                <span class="mb-1 block text-xs font-medium text-muted-foreground">Markdown</span>
                <textarea
                  class="min-h-48 w-full rounded-lg border border-input bg-background px-3 py-2 font-mono text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                  value={configString(draft().config, "markdown") ?? ""}
                  onInput={(event) =>
                    setDraft((value) => ({
                      ...value,
                      config: { ...value.config, markdown: event.currentTarget.value },
                    }))
                  }
                />
                <span class="mt-1 block text-xs text-muted-foreground">
                  Supports headings, lists, links, images, bold/italic and fenced code.
                </span>
              </label>
            </Show>

            <Show when={draft().type !== "markdown"}>
              <div class="grid gap-2 sm:grid-cols-2">
                <label>
                  <span class="mb-1 block text-xs font-medium text-muted-foreground">Dataset</span>
                  <select
                    class="h-8 w-full rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                    value={dataset()}
                    onChange={(event) => {
                      const nextDataset = Option.getOrUndefined(
                        decodeDataset(event.currentTarget.value),
                      );

                      if (nextDataset === undefined) return;
                      setDraft((value) => {
                        const config = defaultConfig(value.type);

                        if (value.type === "table")
                          config.columns = [...tableColumnsFor(nextDataset)];

                        if (value.type === "pie" || value.type === "bar")
                          config.dimension = chartDimensionFor(nextDataset);

                        if (value.type === "stat" && config.dimension)
                          config.dimension = chartDimensionFor(nextDataset);

                        config.dataset = nextDataset;

                        if (nextDataset === "users") {
                          delete config.query;
                          config.userFilter = {};
                        } else {
                          delete config.userFilter;
                          config.query = { all: [] };

                          if (nextDataset !== "usage") delete config.licenceStatus;
                        }

                        return {
                          ...value,
                          config: { ...config, dataset: nextDataset },
                        };
                      });
                    }}
                  >
                    <option value="devices">Devices</option>
                    <option value="software">Software inventory</option>
                    <option value="patch">Patch compliance</option>
                    <option value="users">Users (directory)</option>
                    <Show when={can("applications.read")}>
                      <option value="usage">Usage &amp; licences</option>
                    </Show>
                  </select>
                </label>
                <Show when={draft().type === "pie" || draft().type === "bar"}>
                  <label>
                    <span class="mb-1 block text-xs font-medium text-muted-foreground">
                      Group by
                    </span>
                    <select
                      class="h-8 w-full rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                      value={configString(draft().config, "dimension") ?? "platform"}
                      onChange={(event) =>
                        setDraft((value) => ({
                          ...value,
                          config: { ...value.config, dimension: event.currentTarget.value },
                        }))
                      }
                    >
                      <For each={dimensionOptions()}>
                        {([id, label]) => <option value={id}>{label}</option>}
                      </For>
                    </select>
                  </label>
                </Show>
                <Show when={draft().type === "stat"}>
                  <label>
                    <span class="mb-1 block text-xs font-medium text-muted-foreground">
                      Caption
                    </span>
                    <Input
                      class="h-8"
                      value={configString(draft().config, "label") ?? ""}
                      placeholder="devices"
                      onInput={(event) =>
                        setDraft((value) => ({
                          ...value,
                          config: { ...value.config, label: event.currentTarget.value },
                        }))
                      }
                    />
                  </label>
                  <label>
                    <span class="mb-1 block text-xs font-medium text-muted-foreground">
                      Breakdown
                    </span>
                    <select
                      class="h-8 w-full rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                      value={configString(draft().config, "dimension") ?? ""}
                      onChange={(event) => {
                        const dimension = event.currentTarget.value;

                        setDraft((value) => {
                          const config = { ...value.config };

                          if (dimension) config.dimension = dimension;
                          else delete config.dimension;

                          return { ...value, config };
                        });
                      }}
                    >
                      <option value="">None</option>
                      <For each={dimensionOptions()}>
                        {([id, label]) => <option value={id}>{label}</option>}
                      </For>
                    </select>
                  </label>
                </Show>
              </div>

              <Show
                when={dataset() !== "users" && dataset() !== "usage"}
                fallback={
                  <Show
                    when={dataset() === "usage"}
                    fallback={
                      <div class="rounded-lg border border-border bg-surface p-2.5">
                        <label class="block">
                          <span class="mb-1 block text-xs font-medium text-muted-foreground">
                            Directory filter
                          </span>
                          <select
                            class="h-8 w-full rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                            value={configUserStatus(draft().config)}
                            onChange={(event) => {
                              const status = event.currentTarget.value;

                              const userFilter: MutableJsonObject =
                                status === "all" ? {} : { status };

                              setDraft((value) => ({
                                ...value,
                                config: { ...value.config, userFilter },
                              }));
                            }}
                          >
                            <option value="all">All users</option>
                            <option value="active">Active only</option>
                            <option value="disabled">Inactive only</option>
                          </select>
                        </label>
                        <p class="mt-1.5 text-xs text-muted-foreground">
                          The tenant directory, including people who have never signed in. Inactive
                          people are accounts an administrator disabled.
                        </p>
                      </div>
                    }
                  >
                    <div class="rounded-lg border border-border bg-surface p-2.5">
                      <label class="block">
                        <span class="mb-1 block text-xs font-medium text-muted-foreground">
                          Licence status
                        </span>
                        <select
                          class="h-8 w-full rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring/30"
                          value={configLicenceStatus(draft().config)}
                          onChange={(event) => {
                            const status = event.currentTarget.value;

                            setDraft((value) => {
                              const config = { ...value.config };

                              if (status === "all") delete config.licenceStatus;
                              else config.licenceStatus = status;

                              return { ...value, config };
                            });
                          }}
                        >
                          <option value="all">All titles</option>
                          <option value="over-allocated">Over-allocated only</option>
                          <option value="unused">Unused only</option>
                          <option value="compliant">Compliant only</option>
                          <option value="unknown">Unknown only</option>
                        </select>
                      </label>
                      <p class="mt-1.5 text-xs text-muted-foreground">
                        Aggregated foreground time from macOS agents, compared with each
                        licence's seats. Platforms without a sampler stay unknown, never zero.
                      </p>
                    </div>
                  </Show>
                }
              >
                <div class="rounded-lg border border-border bg-surface p-2.5">
                  <DeviceQueryBuilder
                    compact
                    dataset={dataset()}
                    disabled={saveWidget.isPending}
                    query={Option.getOrUndefined(decodeDeviceQuery(draft().config.query)) ?? null}
                    onChange={(query) =>
                      setDraft((value) => ({
                        ...value,
                        config: { ...value.config, query: query ?? { all: [] } },
                      }))
                    }
                  />
                </div>
              </Show>

              <Show when={draft().type === "table"}>
                <div>
                  <span class="mb-1.5 block text-xs font-medium text-muted-foreground">
                    Columns
                  </span>
                  <div class="flex flex-wrap gap-1.5">
                    <For each={columnOptions()}>
                      {([id, label]) => {
                        const checked = () => configColumns(draft().config).includes(id);

                        return (
                          <Button
                            type="button"
                            size="xs"
                            variant={checked() ? "secondary" : "ghost"}
                            aria-pressed={checked() ? "true" : "false"}
                            onClick={() => toggleColumn(id)}
                          >
                            {label}
                          </Button>
                        );
                      }}
                    </For>
                  </div>
                </div>
              </Show>
            </Show>

            <Show when={formError()}>
              <p role="alert" class="text-xs text-destructive">
                {formError()}
              </p>
            </Show>
          </div>
          <DialogFooter class="mt-4">
            <Button variant="outline" onClick={() => setEditorOpen(false)}>
              Cancel
            </Button>
            <Button
              disabled={saveWidget.isPending || !draft().title.trim()}
              onClick={() => saveWidget.mutate()}
            >
              {saveWidget.isPending ? "Saving…" : editingWidget() ? "Save widget" : "Add widget"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <p class="text-xs text-muted-foreground">
        Shared with everyone in this tenant.
        <Show when={settledQueryData(dashboard)?.updatedAt}>
          {" "}
          Last updated{" "}
          <TimeHoverCard
            label="Dashboard updated"
            value={settledQueryData(dashboard)!.updatedAt}
            class="inline w-auto"
          />
          .
        </Show>
      </p>

      <ConfirmDialog
        open={confirmDeleteDashboard()}
        onOpenChange={setConfirmDeleteDashboard}
        title={`Delete “${settledQueryData(dashboard)?.name ?? "this dashboard"}”?`}
        description="This removes the dashboard and its layout. This cannot be undone."
        confirmLabel="Delete dashboard"
        destructive
        pending={removeDashboard.isPending}
        onConfirm={() => removeDashboard.mutate()}
      />

      <ConfirmDialog
        open={removeWidgetTarget() !== null}
        onOpenChange={(open) => {
          if (!open) setRemoveWidgetTarget(null);
        }}
        title={`Remove “${removeWidgetTarget()?.title ?? "this widget"}”?`}
        description="The widget and its layout position are removed from this dashboard."
        confirmLabel="Remove widget"
        destructive
        pending={removeWidget.isPending}
        onConfirm={() => {
          const target = removeWidgetTarget();

          if (target) removeWidget.mutate(target);
        }}
      />
    </Page>
  );
}
