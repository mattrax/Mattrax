import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Loading,
  onCleanup,
  Show,
  untrack,
} from "solid-js";
import { Match, Option, Schema } from "effect";
import type { MdmColumn, MdmSortState } from "~/components/mdm/entity-table";
import { attributeColumnHiddenByDefault } from "~/components/mdm/table-columns";
import TimeHoverCard from "~/components/time-hover-card";
import { Button } from "@mattrax/ui";
import { Badge, EmptyState, FilterBar, NativeSelect, Skeleton } from "@mattrax/ui";
import type { FilterCondition, FilterField } from "@mattrax/ui";
import {
  Activity,
  BookOpen,
  Calendar,
  Clock,
  HardDrive,
  KeyRound,
  Laptop,
  Monitor,
  MonitorSmartphone,
  Package,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  Smartphone,
  UsersRound,
  Wifi,
} from "~/components/ui/app-icons";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { formatDeviceQueryText, parseDeviceQueryText } from "@mattrax/enterprise-domain/client";
import {
  DEVICE_SEARCH_MAX_OFFSET,
  WindowsActivationStatus,
  isAppleWatchDevice,
} from "@mattrax/enterprise-domain/client";
import type {
  DeviceHealthFilter,
  DeviceHealthLevel,
  DeviceHealthReason,
  DeviceQuery,
  DeviceRow,
} from "@mattrax/enterprise-domain/client";
import type { DeviceSearchMatch } from "~/lib/device-view-query";
import {
  DEVICE_IMPORT_MAX_ROWS,
  parseDeviceImportCsv,
  toDeviceImportPayload,
} from "~/lib/device-import";
import type { DeviceImportParseResult } from "~/lib/device-import";
import { healthRank } from "~/lib/device-health";
import { OsVersionTag } from "~/components/software-update-badge";
import { decodeSoftwareUpdate } from "~/lib/software-updates";
import { decodeDeviceSearchParams, readDeviceSearchParams, routes } from "~/lib/routes";
import { collectAllMatching } from "~/lib/bulk-selection";
import { downloadBlob } from "~/lib/download";
import {
  DEVICE_LIST_DEFAULT_PAGE_SIZE,
  DEVICE_LIST_MAX_PAGE_SIZE,
  DEVICE_SEARCH_DEFAULT_MATCH,
  deviceFilterConditions,
  deviceSearchQueryFromParams,
  staleDaysValue,
} from "~/lib/device-view-query";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { useDevicePageDeps } from "./device-page-deps";

const DEFAULT_PAGE_SIZE = DEVICE_LIST_DEFAULT_PAGE_SIZE;

const MAX_PAGE_SIZE = DEVICE_LIST_MAX_PAGE_SIZE;

/** The deepest page the device search will serve for this page size. */
const clampPage = (page: number, size: number) =>
  Math.min(page, Math.floor(DEVICE_SEARCH_MAX_OFFSET / Math.max(size, 1)));

/** Keep the page frame visible while the first device search is in flight. */
function DevicesTableSkeleton() {
  return (
    <div
      data-testid="devices-table-skeleton"
      aria-busy="true"
      class="overflow-hidden rounded-xl border border-border bg-card"
    >
      <span role="status" class="sr-only">
        Loading rows…
      </span>
      <For each={[0, 1, 2, 3, 4, 5]}>{() => <Skeleton class="h-9" />}</For>
    </div>
  );
}

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const tenantId = args.params.tenantId;

    if (!tenantId) return;

    // Build the destination key from the URL, including filters and paging, so
    // a `?health=missing` or saved-view link warms the exact request the table
    // will read instead of skipping the search.
    const destinationSearch = deviceSearchQueryFromParams(
      decodeDeviceSearchParams(args.location.query),
    );

    return preloadPageWithPermissions(args, [
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureInfiniteQueryData(
            enterpriseQueries.searchDevices(tenantId, destinationSearch),
          ),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.attributes(tenantId)),
      },
    ]);
  },
};

const statusMeta = {
  enrolled: { variant: "success", dot: "success" },
  enrolling: { variant: "brand", dot: "info" },
  unenrolling: { variant: "warning", dot: "warning" },
  unenrolled: { variant: "outline", dot: "neutral" },
} as const satisfies Record<DeviceRow["status"], { variant: string; dot: string }>;

const healthMeta = {
  healthy: { variant: "success", dot: "success", label: "Healthy" },
  attention: { variant: "warning", dot: "warning", label: "Attention" },
  missing: { variant: "info", dot: "info", label: "MIA" },
  critical: { variant: "destructive", dot: "destructive", label: "Critical" },
  unknown: { variant: "outline", dot: "neutral", label: "Unknown" },
} as const satisfies Record<DeviceHealthLevel, { variant: string; dot: string; label: string }>;

type DeviceActivationStatus = WindowsActivationStatus;

type DeviceActivationFilter = DeviceActivationStatus | "";

type LocalAccountFilter = "without-secure-token" | "not-seen-30-days" | "";

const activationMeta = {
  activated: { variant: "success", dot: "success", label: "Activated" },
  "not-activated": { variant: "warning", dot: "warning", label: "Not activated" },
  unknown: { variant: "outline", dot: "neutral", label: "Unknown" },
} as const;

const isActivationStatus = Schema.is(WindowsActivationStatus);

const isStatus = (value: string): value is keyof typeof statusMeta => value in statusMeta;

const isHealthLevel = (value: string): value is keyof typeof healthMeta => value in healthMeta;

/** Status is the only thing that earns colour in a row. */
function DeviceStatusTag(props: { status: string }) {
  const meta = () => (isStatus(props.status) ? statusMeta[props.status] : statusMeta.unenrolled);

  return (
    <Badge variant={meta().variant} dot={meta().dot}>
      <span class="capitalize">{props.status}</span>
    </Badge>
  );
}

function DeviceHealthTag(props: {
  level: DeviceHealthLevel;
  reasons?: ReadonlyArray<DeviceHealthReason>;
}) {
  // Test seam: presentational tooltip primitives come from the page deps.
  const { Tooltip, TooltipContent, TooltipTrigger } = useDevicePageDeps().tooltip;
  const meta = () => (isHealthLevel(props.level) ? healthMeta[props.level] : healthMeta.unknown);

  const badge = () => (
    <Badge variant={meta().variant} dot={meta().dot}>
      {meta().label}
    </Badge>
  );

  return (
    <Show when={(props.reasons ?? []).length > 0} fallback={badge()}>
      <Tooltip>
        <span class="inline-flex cursor-default rounded-xs outline-none focus-within:outline-none focus-within:ring-2 focus-within:ring-ring/40">
          <TooltipTrigger
            as="span"
            tabindex={0}
            aria-label={`Health ${meta().label}. ${(props.reasons ?? [])
              .map((reason) => reason.label)
              .join("; ")}`}
          >
            {badge()}
          </TooltipTrigger>
        </span>
        <TooltipContent>
          <p class="text-xs font-medium">
            Why {meta().label === "MIA" ? "MIA" : meta().label.toLowerCase()}
          </p>
          <ul class="mt-1 space-y-0.5 text-xs">
            <For each={props.reasons ?? []}>{(reason) => <li>{reason.label}</li>}</For>
          </ul>
        </TooltipContent>
      </Tooltip>
    </Show>
  );
}

/** Windows activation, when mattraxd has reported it. */
function DeviceActivationTag(props: { status?: WindowsActivationStatus | null }) {
  const meta = () =>
    props.status && isActivationStatus(props.status) ? activationMeta[props.status] : null;

  return (
    <Show when={meta()} fallback={<span class="text-muted-foreground">—</span>}>
      {(value) => (
        <Badge variant={value().variant} dot={value().dot}>
          {value().label}
        </Badge>
      )}
    </Show>
  );
}

const RowGroups = Schema.Struct({
  groups: Schema.optional(Schema.Array(Schema.Struct({ name: Schema.String }))),
});

const decodeRowGroups = Schema.decodeUnknownOption(RowGroups);

/** Search rows carry group names; the base `DeviceRow` type does not. */
const rowGroups = (row: DeviceRow) => Option.getOrUndefined(decodeRowGroups(row))?.groups ?? [];

export default function DevicesPage() {
  const deps = useDevicePageDeps();
  const params = deps.router.useParams();
  const { can, canAny } = deps.permissions.useCan();
  const [searchParams, setSearchParams] = deps.router.useSearchParams();
  const { enterprise, enterpriseQueries } = deps;
  const {
    devicePresence,
    ErrorText,
    LinkButton,
    Page,
    PageHeader,
    PlatformBadge,
    PlatformMark,
    PresenceDot,
    QueryError,
    usePresenceNow,
  } = deps.common;
  const { MdmServerTable } = deps.table;
  const DeviceQueryBuilder = deps.queryBuilder.DeviceQueryBuilder;
  const EntityHoverCard = deps.hoverCard;
  const EntityActions = deps.entityActions;
  const { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } =
    deps.dialog;
  const { Tooltip, TooltipContent, TooltipTrigger } = deps.tooltip;
  // One clock for every row; presence flips to offline with time, not only
  // when a new query arrives.
  const presenceNow = usePresenceNow();

  const search = () => readDeviceSearchParams(searchParams);

  const initialStatus = (): DeviceRow["status"] | "" => search().status ?? "";

  const initialProto = (): DeviceRow["proto"] | "" => search().proto ?? "";

  const initialKind = (): "watch" | "" => (search().kind === "watch" ? "watch" : "");

  const initialStale = (): string => search().staleDays ?? "";

  const initialHealth = (): DeviceHealthFilter | "" => search().health ?? "";

  const initialPush = (): "failing" | "invalid" | "" => search().push ?? "";

  const initialLostMode = (): "active" | "inactive" | "" => {
    const value = search().lostMode;

    return value === "active" || value === "inactive" ? value : "";
  };

  const initialLocalAccount = (): LocalAccountFilter => {
    const value = search().localAccount;

    return value === "without-secure-token" || value === "not-seen-30-days" ? value : "";
  };

  const initialSetup = (): "" | "awaiting" | "complete" => search().setup ?? "";

  const initialNotSeenSince = () => search().notSeenSince ?? "";

  const initialActivation = (): DeviceActivationFilter => search().activation ?? "";

  const initialSort = (): MdmSortState => ({
    id: search().sort ?? "name",
    dir: search().direction ?? "asc",
  });

  const [q, setQ] = createSignal(search().q ?? "");
  const [debouncedQ, setDebouncedQ] = createSignal(search().q ?? "");
  const [match, setMatch] = createSignal<DeviceSearchMatch>(
    search().match ?? DEVICE_SEARCH_DEFAULT_MATCH,
  );
  const [status, setStatus] = createSignal<DeviceRow["status"] | "">(initialStatus());
  const [proto, setProto] = createSignal<DeviceRow["proto"] | "">(initialProto());
  const [kind, setKind] = createSignal<"watch" | "">(initialKind());
  const [groupId, setGroupId] = createSignal(search().groupId ?? "");
  const [staleDays, setStaleDays] = createSignal(initialStale());
  const [health, setHealth] = createSignal<DeviceHealthFilter | "">(initialHealth());
  const [push, setPush] = createSignal<"failing" | "invalid" | "">(initialPush());
  const [lostMode, setLostMode] = createSignal<"active" | "inactive" | "">(initialLostMode());
  const [localAccount, setLocalAccount] = createSignal<LocalAccountFilter>(initialLocalAccount());
  const [setup, setSetup] = createSignal<"" | "awaiting" | "complete">(initialSetup());
  const [notSeenSince, setNotSeenSince] = createSignal(initialNotSeenSince());
  const [activation, setActivation] = createSignal<DeviceActivationFilter>(initialActivation());
  const [attributeKey, setAttributeKey] = createSignal(search().attributeKey ?? "");
  const [attributeValue, setAttributeValue] = createSignal(search().attributeValue ?? "");
  const [sort, setSort] = createSignal<MdmSortState>(initialSort());

  const [deviceQuery, setDeviceQuery] = createSignal<DeviceQuery | null>(
    parseDeviceQueryText(search().query),
  );

  const queryConditionCount = () => {
    const query = deviceQuery();

    return (query?.all?.length ?? 0) + (query?.any?.length ?? 0) + (query?.none?.length ?? 0);
  };

  const clearAdvancedQuery = () => {
    setDeviceQuery(null);
    setPage(0);
  };

  const initialPageSize = () => {
    const value = Number(search().pageSize ?? DEFAULT_PAGE_SIZE);

    return Number.isInteger(value) && value >= 1 && value <= MAX_PAGE_SIZE
      ? value
      : DEFAULT_PAGE_SIZE;
  };

  const initialVisibleColumns = () => {
    const columns = search().columns?.split(",").filter(Boolean);

    return columns && columns.length ? columns : undefined;
  };

  const [pageSize, setPageSize] = createSignal(initialPageSize());
  // Undefined means the table's own persisted/default selection.
  const [viewColumns, setViewColumns] = createSignal<ReadonlyArray<string> | undefined>(
    initialVisibleColumns(),
  );

  // 1-based in the URL so a paged view is shareable; 0-based in state.
  const initialPage = () => {
    const value = Number(search().page ?? "1");

    // A shared link past the offset ceiling is clamped, not sent to the API,
    // where it would be rejected and show an empty table.
    return Number.isInteger(value) && value >= 1 ? clampPage(value - 1, initialPageSize()) : 0;
  };

  const [page, setPage] = createSignal(initialPage());

  const queryClient = useQueryClient();
  const [importOpen, setImportOpen] = createSignal(false);
  const [importFileName, setImportFileName] = createSignal("");
  const [importParsed, setImportParsed] = createSignal<DeviceImportParseResult | null>(null);

  const [importResult, setImportResult] = createSignal<{
    created: number;
    updated: number;
    failed: number;
    results: ReadonlyArray<{ serial: string; status: string; error?: string | null }>;
  } | null>(null);

  const [importing, setImporting] = createSignal(false);
  const [importError, setImportError] = createSignal<unknown>();
  let importFileInput: HTMLInputElement | undefined;

  const resetImport = () => {
    setImportFileName("");
    setImportParsed(null);
    setImportResult(null);
    setImportError(undefined);

    if (importFileInput) importFileInput.value = "";
  };

  const openImport = () => {
    resetImport();
    setImportOpen(true);
  };

  const closeImport = () => {
    setImportOpen(false);

    if (search().import === "1") setSearchParams({ import: "" }, { replace: true });
  };

  const chooseImportFile = () => importFileInput?.click();

  // `?import=1` is a convenience link from enrollment settings. Honour it only
  // for roles that may import; otherwise leave the read surface untouched.
  createEffect(
    () => ({ requested: search().import === "1", writable: can("devices.write") }),
    ({ requested, writable }) => {
      if (!writable) {
        setImportOpen(false);

        return;
      }

      if (requested) openImport();
    },
  );

  const readImportFile = async (file: File | undefined) => {
    resetImport();

    if (!file) return;
    setImportFileName(file.name);

    try {
      setImportParsed(parseDeviceImportCsv(await file.text()));
    } catch (error) {
      setImportError(error);
    }
  };

  const runImport = async () => {
    const parsed = importParsed();

    if (!parsed || parsed.issues.length > 0 || parsed.rows.length === 0) return;
    setImporting(true);
    setImportError(undefined);

    try {
      const result = await enterprise.importDevicePreRegistrations(
        params.tenantId,
        toDeviceImportPayload(parsed.rows),
      );

      setImportResult(result);
      await queryClient.invalidateQueries({
        queryKey: enterpriseKeys.devicePreRegistrations(params.tenantId),
      });
      await queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceSearch(params.tenantId),
      });
    } catch (error) {
      setImportError(error);
    } finally {
      setImporting(false);
    }
  };

  const downloadImportTemplate = () => {
    const csv =
      "serial,name,asset_tag,group,notes\r\nC02EXAMPLE001,Alice's MacBook,AT-1001,Staff,Assigned at intake\r\n";

    downloadBlob(
      new Blob([csv], { type: "text/csv;charset=utf-8" }),
      "device-pre-registrations.csv",
    );
  };

  // Debounce typing so the search endpoint is not hit on every keystroke.
  let settleTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(settleTimer));
  createEffect(
    () => q(),
    (value) => {
      clearTimeout(settleTimer);
      settleTimer = setTimeout(() => {
        setDebouncedQ(value);
        setPage(0);
      }, 250);
    },
  );

  // Mirror the active filters into the URL so reload, back/forward and shared
  // links reproduce the same view. `replace` avoids a history entry per change.
  // Skip the initial run: the signals were seeded from the URL, so rewriting it
  // would start a redundant navigation (and delay other settled work).
  let urlInitialised = false;
  let urlWriteTimer: ReturnType<typeof setTimeout> | undefined;
  /**
   * The last search string this page wrote. A router write is asynchronous, so
   * a control change made in the same window (typing while a sort write is in
   * flight) would otherwise see its own older URL come back and revert the
   * newer local value — which is how the controlled search box lost its text.
   */

  onCleanup(() => clearTimeout(urlWriteTimer));
  createEffect(
    () => ({
      q: debouncedQ(),
      match: match(),
      status: status(),
      proto: proto(),
      kind: kind(),
      groupId: groupId(),
      staleDays: staleDays(),
      health: health(),
      push: push(),
      lostMode: lostMode(),
      localAccount: localAccount(),
      setup: setup(),
      notSeenSince: notSeenSince(),
      activation: activation(),
      attributeKey: attributeKey(),
      attributeValue: attributeValue(),
      sort: sort()?.id ?? "name",
      direction: sort()?.dir ?? "asc",
      query: formatDeviceQueryText(deviceQuery()),
      page: page(),
      columns: viewColumns()?.join(",") ?? "",
      pageSize: pageSize(),
    }),
    (state) => {
      if (!urlInitialised) {
        urlInitialised = true;

        return;
      }

      // Only non-empty parameters go into the URL. Starting from every key
      // with an empty value left `?query=&q=&…` behind when filters cleared.
      const next: Record<string, string> = {};

      if (state.q) next.q = state.q;

      if (state.match !== DEVICE_SEARCH_DEFAULT_MATCH) next.match = state.match;

      if (state.status) next.status = state.status;

      if (state.proto) next.proto = state.proto;

      if (state.kind) next.kind = state.kind;

      if (state.groupId) next.groupId = state.groupId;

      if (state.staleDays) next.staleDays = state.staleDays;

      if (state.health) next.health = state.health;

      if (state.push) next.push = state.push;

      if (state.lostMode) next.lostMode = state.lostMode;

      if (state.localAccount) next.localAccount = state.localAccount;

      if (state.setup) next.setup = state.setup;

      if (state.notSeenSince) next.notSeenSince = state.notSeenSince;

      if (state.activation) next.activation = state.activation;

      if (state.attributeKey) next.attributeKey = state.attributeKey;

      if (state.attributeValue) next.attributeValue = state.attributeValue;

      if (state.sort && state.sort !== "name") next.sort = state.sort;

      if (state.direction === "desc") next.direction = state.direction;

      if (state.query) next.query = state.query;

      if (state.page > 0) next.page = String(state.page + 1);

      if (state.columns) next.columns = state.columns;

      if (state.pageSize !== DEFAULT_PAGE_SIZE) next.pageSize = String(state.pageSize);

      // Mirror the controls with `replaceState`, not a router navigation.
      // Search-param transitions can remount the route (resetting every
      // control, including text typed while the write was queued) and are
      // dropped if another transition is settling. The URL still reloads and
      // links correctly; the page's signals are the source of truth.
      clearTimeout(urlWriteTimer);
      urlWriteTimer = setTimeout(() => {
        const search = new URLSearchParams(next).toString();
        const url = `${window.location.pathname}${search ? `?${search}` : ""}`;
        window.history.replaceState(window.history.state, "", url);
      }, 150);
    },
  );

  // Keep the controls in sync when the URL changes from back/forward or a link.
  // Only the parsed URL is tracked here: local control signals must never be
  // read in the same reactive scope, or every keystroke would be mistaken for a
  // URL change and reverted to the last debounced value.
  const urlFilters = createMemo(() => ({
    q: search().q ?? "",
    match: search().match ?? DEVICE_SEARCH_DEFAULT_MATCH,
    status: initialStatus(),
    proto: initialProto(),
    kind: initialKind(),
    groupId: search().groupId ?? "",
    staleDays: initialStale(),
    health: initialHealth(),
    push: initialPush(),
    lostMode: initialLostMode(),
    localAccount: initialLocalAccount(),
    setup: initialSetup(),
    notSeenSince: initialNotSeenSince(),
    activation: initialActivation(),
    attributeKey: search().attributeKey ?? "",
    attributeValue: search().attributeValue ?? "",
    sort: initialSort(),
    query: search().query ?? "",
    page: initialPage(),
    columns: search().columns ?? "",
    pageSize: search().pageSize ?? "",
  }));

  createEffect(
    urlFilters,
    (filters) => {
      // Ignore the echo of our own router write: it may predate a keystroke
      // that has not reached the URL yet, and applying it would discard it.
      // Reads of the controls are deliberately untracked: this effect must run
      // only when the URL changes, not on every keystroke. Reading them inside
      // the compute function would recreate the original feedback loop.
      const local = untrack(() => ({
        q: q(),
        match: match(),
        status: status(),
        proto: proto(),
        kind: kind(),
        groupId: groupId(),
        staleDays: staleDays(),
        health: health(),
        push: push(),
        lostMode: lostMode(),
        localAccount: localAccount(),
        setup: setup(),
        notSeenSince: notSeenSince(),
        activation: activation(),
        attributeKey: attributeKey(),
        attributeValue: attributeValue(),
        sort: sort(),
        deviceQuery: deviceQuery(),
        page: page(),
        columns: viewColumns()?.join(",") ?? "",
        pageSize: pageSize() === DEFAULT_PAGE_SIZE ? "" : String(pageSize()),
      }));

      if (filters.q !== local.q) {
        setQ(filters.q);
        setDebouncedQ(filters.q);
        setPage(0);
      }

      if (filters.match !== local.match) setMatch(filters.match);

      if (filters.status !== local.status) setStatus(filters.status);

      if (filters.proto !== local.proto) setProto(filters.proto);

      if (filters.kind !== local.kind) {
        setKind(filters.kind);
        setPage(0);
      }

      if (filters.groupId !== local.groupId) setGroupId(filters.groupId);

      if (filters.staleDays !== local.staleDays) setStaleDays(filters.staleDays);

      if (filters.health !== local.health) setHealth(filters.health);

      if (filters.push !== local.push) setPush(filters.push);

      if (filters.lostMode !== local.lostMode) {
        setLostMode(
          filters.lostMode === "active" || filters.lostMode === "inactive" ? filters.lostMode : "",
        );
        setPage(0);
      }

      if (filters.localAccount !== local.localAccount) {
        setLocalAccount(
          filters.localAccount === "without-secure-token" ||
            filters.localAccount === "not-seen-30-days"
            ? filters.localAccount
            : "",
        );
        setPage(0);
      }

      if (filters.setup !== local.setup) setSetup(filters.setup);

      if (filters.notSeenSince !== local.notSeenSince) {
        setNotSeenSince(filters.notSeenSince);
        setPage(0);
      }

      if (filters.activation !== local.activation) {
        setActivation(filters.activation);
        setPage(0);
      }

      if (filters.attributeKey !== local.attributeKey) {
        setAttributeKey(filters.attributeKey);
        setPage(0);
      }

      if (filters.attributeValue !== local.attributeValue) {
        setAttributeValue(filters.attributeValue);
        setPage(0);
      }

      if (
        local.sort?.id !== filters.sort?.id ||
        (local.sort?.dir ?? "asc") !== (filters.sort?.dir ?? "asc")
      )
        setSort(filters.sort ?? { id: "name", dir: "asc" });
      const nextQuery = parseDeviceQueryText(filters.query);

      if (formatDeviceQueryText(nextQuery) !== formatDeviceQueryText(local.deviceQuery)) {
        setDeviceQuery(nextQuery);
        setPage(0);
      }

      // A shared `?page=3` link (or back/forward) restores the page index.
      if (filters.page !== local.page) setPage(clampPage(filters.page, pageSize()));

      if (filters.columns !== local.columns)
        setViewColumns(filters.columns ? filters.columns.split(",").filter(Boolean) : undefined);

      if (filters.pageSize !== local.pageSize) {
        const size = filters.pageSize ? Number(filters.pageSize) : DEFAULT_PAGE_SIZE;

        setPageSize(size);
        setPage((current) => clampPage(current, size));
      }
    },
    { defer: true },
  );

  const sortField = ():
    | "name"
    | "lastSeenAt"
    | "enrolledAt"
    | "status"
    | "health"
    | "activation" => {
    const id = sort()?.id;

    return id === "lastSeenAt" ||
      id === "enrolledAt" ||
      id === "status" ||
      id === "health" ||
      id === "activation"
      ? id
      : "name";
  };

  const filters = () => ({
    q: debouncedQ() || undefined,
    match: match(),
    status: status() || undefined,
    proto: proto() || undefined,
    kind: kind() || undefined,
    groupId: groupId() || undefined,
    staleDays: staleDays() ? Number(staleDays()) : undefined,
    health: health() || undefined,
    push: push() || undefined,
    lostMode: lostMode() || undefined,
    localAccount: localAccount() || undefined,
    setup: setup() || undefined,
    notSeenSince: notSeenSince() || undefined,
    activation: activation() || undefined,
    attributes:
      attributeKey() && attributeValue()
        ? JSON.stringify({ [attributeKey()]: attributeValue() })
        : undefined,
    query: formatDeviceQueryText(deviceQuery()) || undefined,
    sort: sortField(),
    direction: sort()?.dir ?? "asc",
  });

  const devices = useInfiniteQuery(() =>
    enterpriseQueries.searchDevices(params.tenantId, {
      ...filters(),
      limit: pageSize(),
      // A page deep link starts the infinite list at that page; scrolling
      // continues from there instead of the reader losing their place. The
      // offset stays inside the API's ceiling even if a page-size change made
      // the current page index too deep.
      offset: Math.min(page() * pageSize(), DEVICE_SEARCH_MAX_OFFSET),
    }),
  );

  const deviceRows = () => devices.data?.pages.flatMap((page) => page.devices) ?? [];

  // A page link past the end would otherwise show an empty table with no way
  // back; return to the first page instead. Read the result only once it has
  // settled: the first read of a pending query suspends its owner, and that
  // owner sits above the table's Loading boundary, so doing it here would hide
  // the whole Devices frame while the initial search is in flight.
  createEffect(
    () => ({
      ready: devices.isSuccess,
      page: page(),
      offset: Math.min(page() * pageSize(), DEVICE_SEARCH_MAX_OFFSET),
      requested: page() * pageSize(),
    }),
    ({ ready, page, offset, requested }) => {
      if (!ready || page === 0) return;

      const rowCount = deviceRows().length;
      const total = devices.data?.pages.at(-1)?.total ?? 0;

      if (requested > DEVICE_SEARCH_MAX_OFFSET || rowCount === 0 || offset >= total) setPage(0);
    },
  );

  const groups = useQuery(() => ({
    ...deps.enterpriseQueries.list(params.tenantId, "group"),
    placeholderData: { rows: [], total: 0 },
  }));

  const attributeDefinitions = useQuery(() => ({
    queryKey: enterpriseKeys.attributes(params.tenantId),
    queryFn: () => enterprise.listAttributes(params.tenantId),
    placeholderData: { rows: [] },
  }));

  const filterFields = createMemo<FilterField[]>(() => {
    const attributes = (attributeDefinitions.data?.rows ?? []).filter(
      (definition) => definition.visibility === "visible",
    );
    const staleOptions = [
      { value: "7", label: "Not in 7 days" },
      { value: "30", label: "Not in 30 days" },
      { value: "90", label: "Not in 90 days" },
    ];

    if (staleDays() && !staleOptions.some((option) => option.value === staleDays()))
      staleOptions.unshift({
        value: staleDays(),
        label: `Not in ${staleDays()} days`,
      });

    return [
      {
        id: "status",
        label: "Status",
        icon: Activity,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "enrolling", label: "Enrolling" },
          { value: "enrolled", label: "Enrolled" },
          { value: "unenrolling", label: "Unenrolling" },
          { value: "unenrolled", label: "Unenrolled" },
        ],
      },
      {
        id: "proto",
        label: "Platform",
        icon: Laptop,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "apple", label: "Apple" },
          { value: "win", label: "Windows" },
          { value: "android", label: "Android" },
        ],
      },
      {
        id: "kind",
        label: "Device type",
        icon: Smartphone,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [{ value: "watch", label: "Apple Watch" }],
      },
      {
        id: "groupId",
        label: "Group",
        icon: UsersRound,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: (groups.data?.rows ?? []).map((group) => ({ value: group.id, label: group.name })),
      },
      {
        id: "health",
        label: "Health",
        icon: ShieldCheck,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "healthy", label: "Healthy" },
          { value: "attention", label: "Attention" },
          { value: "missing", label: "MIA (still enrolled)" },
          { value: "critical", label: "Critical" },
          { value: "stale", label: "Stale" },
          { value: "unknown", label: "Unknown" },
        ],
      },
      {
        id: "push",
        label: "Push delivery",
        icon: Wifi,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "failing", label: "Failing" },
          { value: "invalid", label: "Invalid token" },
        ],
      },
      {
        id: "lostMode",
        label: "Lost Mode",
        icon: Smartphone,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "active", label: "In Lost Mode" },
          { value: "inactive", label: "Not in Lost Mode" },
        ],
      },
      {
        id: "localAccount",
        label: "Local accounts",
        icon: MonitorSmartphone,
        group: "macOS",
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "without-secure-token", label: "Account without SecureToken" },
          { value: "not-seen-30-days", label: "Inventory not refreshed in 30 days" },
        ],
      },
      {
        id: "setup",
        label: "ADE setup",
        icon: Laptop,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "awaiting", label: "Awaiting Setup Assistant" },
          { value: "complete", label: "Released" },
        ],
      },
      {
        id: "notSeenSince",
        label: "Last seen before",
        icon: RefreshCw,
        kind: "text",
        operators: [{ value: "is", label: "before" }],
        placeholder: "2026-01-01T00:00:00.000Z",
      },
      {
        id: "activation",
        label: "Windows activation",
        icon: ShieldCheck,
        group: "Windows",
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: [
          { value: "activated", label: "Activated" },
          { value: "not-activated", label: "Not activated" },
          { value: "unknown", label: "Unknown" },
        ],
      },
      ...attributes.map<FilterField>((definition) => {
        const kind = Match.value(definition.type).pipe(
          Match.when("select", () => "select" as const),
          Match.when("boolean", () => "select" as const),
          Match.when("number", () => "number" as const),
          Match.orElse(() => "text" as const),
        );

        const options = Match.value(definition.type).pipe(
          Match.when("boolean", () => [
            { value: "true", label: "Yes" },
            { value: "false", label: "No" },
          ]),
          Match.when("select", () =>
            (definition.options ?? []).map((option) => ({ value: option, label: option })),
          ),
          Match.orElse(() => undefined),
        );

        return {
          id: `attr:${definition.key}`,
          label: definition.label,
          icon: SlidersHorizontal,
          group: "Attributes",
          kind,
          operators: [{ value: "is", label: "is" }],
          options,
          placeholder: "Attribute value",
        };
      }),
      {
        id: "staleDays",
        label: "Last seen",
        icon: RefreshCw,
        kind: "select",
        operators: [{ value: "is", label: "is" }],
        options: staleOptions,
      },
    ];
  });

  const filterConditions = createMemo<FilterCondition[]>(() =>
    deviceFilterConditions({
      status: status(),
      proto: proto(),
      kind: kind(),
      groupId: groupId(),
      health: health(),
      push: push(),
      lostMode: lostMode(),
      localAccount: localAccount(),
      setup: setup(),
      notSeenSince: notSeenSince(),
      activation: activation(),
      staleDays: staleDays(),
      attributeKey: attributeKey(),
      attributeValue: attributeValue(),
    }),
  );

  const applyFilters = (next: ReadonlyArray<FilterCondition>) => {
    setStatus("");
    setProto("");
    setKind("");
    setGroupId("");
    setHealth("");
    setPush("");
    setLostMode("");
    setLocalAccount("");
    setSetup("");
    setNotSeenSince("");
    setActivation("");
    setStaleDays("");
    setAttributeKey("");
    setAttributeValue("");

    for (const condition of next) {
      const value = condition.values[0] ?? "";

      if (!value) continue;

      if (condition.field.startsWith("attr:")) {
        setAttributeKey(condition.field.slice("attr:".length));
        setAttributeValue(value);
        continue;
      }

      if (condition.field === "status")
        setStatus(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(
              Schema.Literals(["enrolling", "enrolled", "unenrolling", "unenrolled"]),
            )(value),
          ) ?? "",
        );
      else if (condition.field === "proto")
        setProto(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(Schema.Literals(["apple", "win", "android"]))(value),
          ) ?? "",
        );
      else if (condition.field === "kind") setKind(value === "watch" ? "watch" : "");
      else if (condition.field === "groupId") setGroupId(value);
      else if (condition.field === "health")
        setHealth(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(
              Schema.Literals(["healthy", "attention", "missing", "critical", "unknown", "stale"]),
            )(value),
          ) ?? "",
        );
      else if (condition.field === "push")
        setPush(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(Schema.Literals(["failing", "invalid"]))(value),
          ) ?? "",
        );
      else if (condition.field === "lostMode")
        setLostMode(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(Schema.Literals(["active", "inactive"]))(value),
          ) ?? "",
        );
      else if (condition.field === "localAccount")
        setLocalAccount(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(
              Schema.Literals(["without-secure-token", "not-seen-30-days"]),
            )(value),
          ) ?? "",
        );
      else if (condition.field === "setup")
        setSetup(
          Option.getOrUndefined(
            Schema.decodeUnknownOption(Schema.Literals(["awaiting", "complete"]))(value),
          ) ?? "",
        );
      else if (condition.field === "notSeenSince") setNotSeenSince(value);
      else if (condition.field === "activation")
        setActivation(isActivationStatus(value) ? value : "");
      else if (condition.field === "staleDays") setStaleDays(staleDaysValue(value) ?? "");
    }

    setPage(0);
  };

  /**
   * One table column per visible custom attribute. Only the first few are
   * shown by default: an attribute-heavy tenant would otherwise push the
   * operational columns past the first viewport. The rest stay in the Columns
   * menu and are still searchable.
   */
  const attributeColumns = () =>
    (attributeDefinitions.data?.rows ?? [])
      .filter((definition) => definition.visibility === "visible")
      .map((definition, index) => ({
        id: `attribute:${definition.key}`,
        header: definition.label,
        defaultHidden: attributeColumnHiddenByDefault(index),
        search: (row: DeviceRow) => row.attributes?.[definition.key],
        cell: (row: DeviceRow) => {
          const value = row.attributes?.[definition.key];

          if (value === undefined || value === "") return "—";

          if (definition.type === "boolean") return value === "true" ? "Yes" : "No";

          return value;
        },
      }));

  const deviceColumns = createMemo<MdmColumn<DeviceRow>[]>(() => [
    ...attributeColumns(),
    {
      id: "name",
      header: "Name",
      icon: Laptop,
      sort: (row) => row.name,
      search: (row) => row.name,
      cell: (row) => (
        <span class="flex items-center gap-2">
          <PlatformMark proto={row.proto} />
          <EntityHoverCard
            preview={{ kind: "device", device: row }}
            href={routes.tenant(params.tenantId).device(row.id)}
            class="font-medium text-foreground decoration-border underline-offset-2 hover:underline"
          >
            {row.name}
          </EntityHoverCard>
        </span>
      ),
    },
    {
      id: "status",
      header: "Status",
      icon: Activity,
      sort: (row) => row.status,
      cell: (row) => <DeviceStatusTag status={row.status} />,
    },
    {
      id: "health",
      header: "Health",
      icon: ShieldCheck,
      // The API sorts this column (health is derived, not stored); the
      // local comparator keeps the same worst-first order if a row set is
      // ever sorted on the client.
      sort: (row) => healthRank(row.health?.level),
      sortId: "health",
      cell: (row) => (
        <DeviceHealthTag level={row.health?.level ?? "unknown"} reasons={row.health?.reasons} />
      ),
    },
    {
      // Keep the saved-view id: the column used to show update status.
      id: "osUpdate",
      header: "OS version",
      icon: Monitor,
      cell: (row) => (
        <OsVersionTag
          proto={row.proto}
          version={row.osVersion}
          build={row.osBuild}
          info={decodeSoftwareUpdate(row.osUpdate)}
        />
      ),
    },
    {
      id: "platform",
      header: "Platform",
      icon: MonitorSmartphone,
      cell: (row) => (
        <span class="inline-flex items-center gap-1.5">
          <PlatformBadge proto={row.proto} />
          <Show when={isAppleWatchDevice(row)}>
            <Badge variant="outline">Watch</Badge>
          </Show>
        </span>
      ),
    },
    {
      id: "activation",
      header: "Activation",
      icon: KeyRound,
      // Sorted by the API in administrative order (activated,
      // not-activated, unknown); the local comparator only matters if a
      // row set is ever sorted on the client.
      sort: (row) => row.windowsActivationStatus ?? "",
      sortId: "activation",
      cell: (row) => <DeviceActivationTag status={row.windowsActivationStatus} />,
      defaultHidden: true,
    },
    {
      id: "serial",
      header: "Serial",
      icon: HardDrive,
      search: (row) => row.serial,
      cell: (row) => (
        <span class="font-mono text-xs text-muted-foreground">{row.serial ?? "Unknown"}</span>
      ),
    },
    {
      id: "model",
      header: "Model",
      icon: Laptop,
      search: (row) => row.model,
      cell: (row) => <span class="text-muted-foreground">{row.model ?? "Unknown"}</span>,
    },
    {
      id: "assetTag",
      header: "Asset tag",
      icon: Package,
      search: (row) => row.assetTag,
      cell: (row) => row.assetTag ?? "—",
      defaultHidden: true,
    },
    {
      id: "groups",
      header: "Groups",
      icon: UsersRound,
      cell: (row) => {
        const groups = rowGroups(row);

        if (groups.length === 0) return "—";
        const names = groups.map((group) => group.name).join(", ");

        return (
          <Tooltip>
            <span class="inline-flex items-center rounded-md text-xs text-muted-foreground underline decoration-border decoration-dotted underline-offset-4 transition-colors hover:text-foreground focus-within:outline-none focus-within:ring-2 focus-within:ring-ring/40">
              <TooltipTrigger
                type="button"
                aria-label={`${groups.length} group${groups.length === 1 ? "" : "s"}: ${names}`}
              >
                {groups.length} group{groups.length === 1 ? "" : "s"}
              </TooltipTrigger>
            </span>
            <TooltipContent>
              <p class="text-xs font-medium">Groups</p>
              <ul class="mt-1 space-y-0.5 text-xs">
                <For each={groups}>{(group) => <li>{group.name}</li>}</For>
              </ul>
            </TooltipContent>
          </Tooltip>
        );
      },
      defaultHidden: true,
    },
    {
      id: "notes",
      header: "Notes",
      icon: BookOpen,
      search: (row) => row.notes,
      cell: (row) =>
        row.notes ? (
          <span class="line-clamp-2 whitespace-pre-line text-muted-foreground">{row.notes}</span>
        ) : (
          "—"
        ),
      defaultHidden: true,
    },
    {
      id: "enrolledAt",
      header: "Enrolled",
      icon: Calendar,
      sort: (row) => row.enrolledAt,
      sortId: "enrolledAt",
      class: "text-right",
      cell: (row) => (
        <TimeHoverCard
          label="Enrolled"
          value={row.enrolledAt}
          display="utc"
          focusable={false}
          class="w-auto whitespace-nowrap tabular-nums text-xs text-muted-foreground"
        />
      ),
      defaultHidden: true,
    },
    {
      id: "lastSeen",
      header: "Last seen",
      icon: Clock,
      sort: (row) => row.lastSeenAt,
      sortId: "lastSeenAt",
      class: "text-right",
      cell: (row) => {
        const presence = devicePresence(row, presenceNow());

        return (
          <span class="flex items-center justify-end gap-1.5 tabular-nums text-muted-foreground">
            <PresenceDot online={presence.online} />
            <TimeHoverCard
              label={`Last seen (${presence.online ? "online" : "offline"})`}
              value={row.lastSeenAt}
              focusable={false}
              class="w-auto whitespace-nowrap text-xs"
            />
          </span>
        );
      },
    },
  ]);

  const total = () => devices.data?.pages.at(-1)?.total ?? 0;

  // Set when the backend capped the derived-health candidate scan: the total
  // and the pageable rows then describe only that bounded set.
  const truncated = () => devices.data?.pages.at(-1)?.truncated ?? false;

  /**
   * A brand-new tenant with no filters gets the empty state's call to action.
   * The masthead repeats it, so showing both would put two identical
   * "Enroll device" links on screen at once.
   */
  const emptyFleet = () => devices.isSuccess && !hasFilters() && total() === 0;

  /**
   * Resolve every device the active filter matches. The table's "select all
   * matching" option hands the bulk bar this list; each id is still authorised
   * by the API when the action runs.
   */
  const resolveAllDevices = () =>
    collectAllMatching(async (offset, limit) => {
      const result = await enterprise.searchDevices(params.tenantId, {
        ...filters(),
        limit,
        offset,
      });

      return {
        rows: result.devices.map((device) => ({ id: device.id, name: device.name })),
        total: result.total,
      };
    });

  const hasFilters = () =>
    Boolean(
      debouncedQ() ||
      status() ||
      proto() ||
      kind() ||
      groupId() ||
      staleDays() ||
      health() ||
      push() ||
      setup() ||
      notSeenSince() ||
      activation() ||
      attributeKey() ||
      deviceQuery(),
    );

  const clearFilters = () => {
    setQ("");
    setDebouncedQ("");
    setMatch(DEVICE_SEARCH_DEFAULT_MATCH);
    setStatus("");
    setProto("");
    setKind("");
    setGroupId("");
    setStaleDays("");
    setHealth("");
    setPush("");
    setSetup("");
    setNotSeenSince("");
    setActivation("");
    setAttributeKey("");
    setAttributeValue("");
    setDeviceQuery(null);
    setSort({ id: "name", dir: "asc" });
    setPageSize(DEFAULT_PAGE_SIZE);
    setViewColumns(undefined);
    setPage(0);
    // Write immediately as well as through the mirror effect so clearing is
    // reflected even if a signal happened to already hold an empty value.
    window.history.replaceState(window.history.state, "", window.location.pathname);
  };

  return (
    <Page>
      <PageHeader
        title="Devices"
        description="Inventory, sync, and retire enrolled Apple, Windows, and Android devices."
        actions={
          <Show
            when={can("enrollment.write") && !emptyFleet() && (devices.isSuccess || hasFilters())}
          >
            <Button
              as="a"
              href={routes.tenant(params.tenantId).settingsTab("enrollment")}
              size="sm"
            >
              Enroll device
            </Button>
          </Show>
        }
      />

      <QueryError error={groups.error} onRetry={() => void groups.refetch()} />

      <Loading fallback={<DevicesTableSkeleton />}>
        <Show when={truncated()}>
          <p
            role="status"
            class="rounded-md border border-warning/25 bg-warning/[0.06] px-3 py-2 text-xs text-warning-foreground"
          >
            Health results are capped for large fleets, so this list and its total may be
            incomplete. Narrow the filters to see every device.
          </p>
        </Show>
        <Show when={(groups.data?.rows.length ?? 0) < (groups.data?.total ?? 0)}>
          <p
            role="status"
            class="rounded-md border border-warning/25 bg-warning/[0.06] px-3 py-2 text-xs text-warning-foreground"
          >
            Showing the first {groups.data?.rows.length} of {groups.data?.total} groups in the group
            filter; the filter loads one page.
          </p>
        </Show>
        <MdmServerTable<DeviceRow>
          rows={deviceRows()}
          rowNumberStart={page() * pageSize()}
          selectable={canAny(["devices.command", "devices.write", "groups.write"])}
          total={total()}
          pageToken={devices.data?.pages.length ?? 0}
          selectionKey={JSON.stringify(filters())}
          loading={devices.isPending}
          isFetching={devices.isFetching}
          onRefresh={() => void devices.refetch()}
          onLoadMore={() => {
            if (devices.hasNextPage && !devices.isFetchingNextPage && !devices.isFetchNextPageError)
              void devices.fetchNextPage().catch(() => {});
          }}
          hasMore={devices.hasNextPage}
          isLoadingMore={devices.isFetchingNextPage}
          loadMoreError={devices.isFetchNextPageError}
          error={deviceRows().length === 0 ? devices.error : undefined}
          storageKey="devices"
          visibleColumnIds={() => viewColumns()}
          onVisibleColumnsChange={(columns) => setViewColumns(columns)}
          rowHref={(row) => routes.tenant(params.tenantId).device(row.id)}
          searchValue={q()}
          onSearchChange={setQ}
          sortValue={sort()}
          onSortChange={(value) => {
            setSort(value);
            setPage(0);
          }}
          searchPlaceholder={
            match() === "prefix"
              ? "Search name, serial or management ID (starts with)…"
              : "Search name, serial, model, platform, group, notes…"
          }
          searchAdornment={
            <NativeSelect
              aria-label="Free-text search match"
              class="h-7 w-24 shrink-0 text-xs"
              value={match()}
              onChange={(event) => {
                const next = event.currentTarget.value;
                // SAFETY: the two options below are the only values this
                // control renders, and they match DeviceSearchMatch.
                setMatch(next === "substring" ? "substring" : "prefix");
                setPage(0);
              }}
            >
              <option value="substring">Contains</option>
              <option value="prefix">Starts with</option>
            </NativeSelect>
          }
          inlineToolbar={
            <FilterBar
              inline
              fields={filterFields()}
              conditions={filterConditions()}
              onChange={applyFilters}
              hideClear
              filterExtra={
                <Show when={hasFilters()}>
                  <Button variant="ghost" size="xs" onClick={clearFilters}>
                    Clear filters
                  </Button>
                </Show>
              }
              advanced={{
                label: "Advanced query",
                description: "Match devices with all/any/none conditions or the text syntax.",
                activeCount: queryConditionCount(),
                onClear: clearAdvancedQuery,
                content: () => (
                  <div class="space-y-2">
                    <DeviceQueryBuilder
                      compact
                      query={deviceQuery()}
                      onChange={(query) => {
                        setDeviceQuery(query);
                        setPage(0);
                      }}
                    />
                    <p class="text-xs text-muted-foreground">
                      The URL reproduces this filtered view.
                    </p>
                  </div>
                ),
              }}
            />
          }
          actions={(selected, clear, select, selection) => (
            <EntityActions
              entity="device"
              selected={selected}
              clear={clear}
              select={select}
              allMatching={selection.allMatching}
              total={selection.total}
              resolveAll={resolveAllDevices}
            />
          )}
          empty={
            <EmptyState
              icon={<Laptop />}
              title={hasFilters() ? "No matching devices" : "No devices"}
              description={
                hasFilters()
                  ? "No devices match the current filters. Clear them or try a different search."
                  : "Devices will appear here after users enroll through this tenant's enrollment URL."
              }
              action={
                hasFilters() ? (
                  <div class="flex flex-wrap items-center justify-center gap-2">
                    <Show when={match() === "prefix" && debouncedQ()}>
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => {
                          setMatch(DEVICE_SEARCH_DEFAULT_MATCH);
                          setPage(0);
                        }}
                      >
                        Search contains instead
                      </Button>
                    </Show>
                    <Button variant="outline" size="sm" onClick={clearFilters}>
                      Clear filters
                    </Button>
                  </div>
                ) : (
                  <Show when={can("enrollment.write")}>
                    <LinkButton
                      href={routes.tenant(params.tenantId).settingsTab("enrollment")}
                      size="sm"
                    >
                      Enroll device
                    </LinkButton>
                  </Show>
                )
              }
            />
          }
          columns={deviceColumns()}
        />
      </Loading>

      <input
        ref={(element) => {
          importFileInput = element;
        }}
        type="file"
        accept=".csv,text/csv"
        class="hidden"
        onChange={(event) => void readImportFile(event.currentTarget.files?.[0])}
      />

      <Dialog open={importOpen()} onOpenChange={(open) => !open && closeImport()}>
        <DialogContent class="max-h-5/6 max-w-2xl overflow-y-auto">
          <DialogHeader>
            <DialogTitle>Import pre-registered devices</DialogTitle>
            <DialogDescription>
              Columns: <span class="font-mono">serial,name,asset_tag,group,notes</span>. A device is
              matched by serial when it enrolls, then these details are applied automatically.
            </DialogDescription>
          </DialogHeader>

          <Show when={!importResult()}>
            <div class="space-y-4">
              <div class="flex flex-wrap items-center gap-2">
                <Button variant="outline" size="sm" onClick={chooseImportFile}>
                  {importFileName() ? "Choose another CSV" : "Choose CSV"}
                </Button>
                <Button variant="ghost" size="sm" onClick={downloadImportTemplate}>
                  Download template
                </Button>
                <Show when={importFileName()}>
                  <span class="min-w-0 truncate text-xs text-muted-foreground">
                    {importFileName()}
                  </span>
                </Show>
              </div>

              <Show when={importParsed()}>
                {(parsed) => (
                  <div class="space-y-4">
                    <div class="flex flex-wrap items-center gap-2 text-sm">
                      <strong>{parsed().rows.length}</strong>{" "}
                      <span class="text-muted-foreground">
                        row{parsed().rows.length === 1 ? "" : "s"} ready
                      </span>
                      <Show when={parsed().issues.length > 0}>
                        <span class="rounded-full border border-destructive/25 bg-destructive/10 px-2 py-0.5 text-xs font-medium text-destructive">
                          {parsed().issues.length} issue
                          {parsed().issues.length === 1 ? "" : "s"}
                        </span>
                      </Show>
                      <span class="ml-auto text-xs text-muted-foreground">
                        Limit {DEVICE_IMPORT_MAX_ROWS.toLocaleString()} rows
                      </span>
                    </div>

                    <Show when={parsed().issues.length > 0}>
                      <ul class="max-h-40 space-y-1 overflow-y-auto rounded-lg border border-destructive/25 bg-destructive/[0.07] p-3 text-sm text-destructive">
                        <For each={parsed().issues.slice(0, 100)}>
                          {(issue) => (
                            <li>
                              Row {issue.row}: {issue.message}
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>

                    <Show when={parsed().rows.length > 0}>
                      <div class="max-h-64 overflow-auto rounded-lg border border-border">
                        <table class="w-full text-left text-xs">
                          <thead class="sticky top-0 z-10 border-b border-border bg-popover text-xs uppercase tracking-widest text-muted-foreground">
                            <tr>
                              <th class="px-3 py-2 font-medium">Serial</th>
                              <th class="px-3 py-2 font-medium">Name</th>
                              <th class="px-3 py-2 font-medium">Asset tag</th>
                              <th class="px-3 py-2 font-medium">Group</th>
                              <th class="px-3 py-2 font-medium">Notes</th>
                            </tr>
                          </thead>
                          <tbody class="divide-y divide-border">
                            <For each={parsed().rows.slice(0, 20)}>
                              {(row) => (
                                <tr class="transition-colors duration-140 ease-swift hover:bg-hover">
                                  <td class="px-3 py-2 font-mono text-xs">{row.serial}</td>
                                  <td class="px-3 py-2">{row.name ?? "—"}</td>
                                  <td class="px-3 py-2">{row.assetTag ?? "—"}</td>
                                  <td class="px-3 py-2">{row.groupName ?? "—"}</td>
                                  <td class="px-3 py-2 text-muted-foreground">
                                    {row.notes ?? "—"}
                                  </td>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </div>
                      <Show when={parsed().rows.length > 20}>
                        <p class="text-xs text-muted-foreground">
                          Showing the first 20 rows. All {parsed().rows.length} rows will be
                          imported.
                        </p>
                      </Show>
                    </Show>
                  </div>
                )}
              </Show>

              <ErrorText error={importError()} />
              <DialogFooter>
                <Button variant="outline" onClick={closeImport}>
                  Cancel
                </Button>
                <Button
                  disabled={
                    importing() ||
                    !importParsed() ||
                    (importParsed()?.issues.length ?? 1) > 0 ||
                    (importParsed()?.rows.length ?? 0) === 0
                  }
                  onClick={() => void runImport()}
                >
                  {importing()
                    ? "Importing…"
                    : `Import ${importParsed()?.rows.length ?? 0} device${
                        (importParsed()?.rows.length ?? 0) === 1 ? "" : "s"
                      }`}
                </Button>
              </DialogFooter>
            </div>
          </Show>

          <Show when={importResult()}>
            {(result) => (
              <div class="space-y-4">
                <div class="grid grid-cols-3 gap-2 text-center">
                  <div class="rounded-lg border border-success/25 bg-success/10 p-3">
                    <div class="text-2xl font-semibold text-success-foreground">
                      {result().created}
                    </div>
                    <div class="text-xs text-success-foreground">Created</div>
                  </div>
                  <div class="rounded-lg border border-border bg-surface p-3">
                    <div class="text-2xl font-semibold text-foreground">{result().updated}</div>
                    <div class="text-xs text-muted-foreground">Updated</div>
                  </div>
                  <div class="rounded-lg border border-destructive/25 bg-destructive/10 p-3">
                    <div class="text-2xl font-semibold text-destructive">{result().failed}</div>
                    <div class="text-xs text-destructive">Failed</div>
                  </div>
                </div>
                <Show when={result().failed > 0}>
                  <ul class="max-h-48 space-y-1 overflow-y-auto rounded-lg border border-destructive/25 bg-destructive/[0.07] p-3 text-sm text-destructive">
                    <For each={result().results.filter((row) => row.status === "error")}>
                      {(row) => (
                        <li>
                          <span class="font-mono text-xs">{row.serial}</span>:{" "}
                          {row.error ?? "Failed"}
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
                <p class="text-sm text-muted-foreground">
                  Pre-registrations are applied when the matching device enrolls. You can review
                  them in Enrollment settings.
                </p>
                <DialogFooter>
                  <Button variant="outline" onClick={resetImport}>
                    Import another
                  </Button>
                  <Button onClick={closeImport}>Done</Button>
                </DialogFooter>
              </div>
            )}
          </Show>
        </DialogContent>
      </Dialog>
    </Page>
  );
}
