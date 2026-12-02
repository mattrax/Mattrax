// @vitest-environment happy-dom
import { DeviceId, GroupId } from "@mattrax/crypto";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import {
  QueryClient,
  QueryClientProvider,
  infiniteQueryOptions,
  queryOptions,
} from "@tanstack/solid-query";
import { flush } from "solid-js";
import { Option, Schema } from "effect";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceRow } from "@mattrax/enterprise-domain/client";
import { enterprise as realEnterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries as realEnterpriseQueries } from "~/lib/enterprise/queries";
import { asFake, recorder } from "../../../../../../../../packages/config/testing/recorder.ts";
import DeviceDetailPage from "./[deviceId]";
import DevicesPage from "./index";
import { DevicePageDepsProvider } from "./device-page-deps";
import type { DevicePageDeps } from "./device-page-deps";

const at = "2026-11-24T12:00:00.000Z";

// Recorders replace test spies; every fake is rebuilt per test so no call or
// implementation leaks into another case.
const makeApi = () => ({
  getDevice: recorder<unknown[], Promise<DeviceRow>>(),
  searchDevices: recorder<unknown[], Promise<{ devices: DeviceRow[]; total: number }>>(
    async () => ({ devices: [], total: 0 }),
  ),
  list: recorder<unknown[], Promise<{ rows: unknown[]; total: number }>>(async () => ({
    rows: [],
    total: 0,
  })),
  deviceHandoverImpact: recorder<unknown[], Promise<{ devices: unknown[]; canExport: boolean }>>(
    async () => ({ devices: [], canExport: true }),
  ),
  listDeviceCommands: recorder<unknown[], Promise<{ commands: unknown[] }>>(async () => ({
    commands: [],
  })),
  getDeviceHealth: recorder<unknown[], Promise<unknown>>(async () => ({
    health: { level: "healthy", reasons: [], lastSeenAt: at, stale: false },
    declarations: [],
    certificates: [],
    managedCertificates: [],
    push: { configured: false, consecutiveFailures: 0, invalidToken: false },
  })),
  getDeviceActivity: recorder<unknown[], Promise<{ events: unknown[]; hasMore: boolean }>>(
    async () => ({ events: [], hasMore: false }),
  ),
  getDeviceWindowsSecurity: recorder<unknown[], Promise<unknown>>(async () => ({
    platformSupported: true,
    laps: { supported: true, configured: false, retrievable: false },
    bitlocker: {
      encrypted: false,
      joined: false,
      rotationInProgress: false,
      keys: [],
      escrowMissing: false,
    },
  })),
  listDeviceDiagnostics: recorder<unknown[], Promise<{ supported: boolean; archives: unknown[] }>>(
    async () => ({ supported: true, archives: [] }),
  ),
  listWindowsFailures: recorder<
    unknown[],
    Promise<{ retentionDays: number; count: number; failures: unknown[] }>
  >(async () => ({ retentionDays: 30, count: 0, failures: [] })),
  listAttributes: recorder<unknown[], Promise<{ rows: unknown[] }>>(async () => ({ rows: [] })),
  listDeviceAttributeCollection: recorder<unknown[], Promise<{ collection: object }>>(async () => ({
    collection: {},
  })),
  listDirectory: recorder<unknown[], Promise<{ users: unknown[]; groups: unknown[] }>>(
    async () => ({ users: [], groups: [] }),
  ),
  searchUsers: recorder<unknown[], Promise<{ users: unknown[]; total: number }>>(async () => ({
    users: [],
    total: 0,
  })),
  getDeviceUsers: recorder<unknown[], Promise<{ users: unknown[] }>>(async () => ({ users: [] })),
  listDeviceAppleUsers: recorder<unknown[], Promise<{ users: unknown[]; enrollmentMode: string }>>(
    async () => ({ users: [], enrollmentMode: "device" }),
  ),
  getAppleBusinessManager: recorder<
    unknown[],
    Promise<{
      configured: boolean;
      status: string;
      deviceCount: number;
      assignedCount: number;
    }>
  >(async () => ({
    configured: false,
    status: "unconfigured",
    deviceCount: 0,
    assignedCount: 0,
  })),
  getAbmDevice: recorder<unknown[], Promise<unknown>>(async () => {
    throw new Error("ABM is not configured");
  }),
  getDeviceEffectivePolicy: recorder<
    unknown[],
    Promise<{
      configurations: unknown[];
      policies: unknown[];
      overridden: unknown[];
      exclusions: unknown[];
    }>
  >(async () => ({ configurations: [], policies: [], overridden: [], exclusions: [] })),
  listDeviceApplications: recorder<unknown[], Promise<{ applications: unknown[] }>>(async () => ({
    applications: [],
  })),
  getDeviceRestrictedSoftware: recorder<
    unknown[],
    Promise<{ violations: unknown[]; rules: unknown[] }>
  >(async () => ({ violations: [], rules: [] })),
  saveGroup: recorder<unknown[], Promise<unknown>>(async () => undefined),
});

let api = makeApi();
let params = { tenantId: "tenant-1", deviceId: "dv_device-1" };

const settled = <T,>(key: readonly unknown[], data: NonNullable<T>) =>
  queryOptions({
    queryKey: key,
    queryFn: async () => data,
    initialData: data,
    staleTime: Number.POSITIVE_INFINITY,
  });

// The fake components keep the same DOM shapes the assertions rely on.
const common = {
  Page: (props: { children?: JSX.Element }) => <main>{props.children}</main>,
  PageHeader: (props: { title: string; children?: JSX.Element }) => (
    <header>
      <h1>{props.title}</h1>
      {props.children}
    </header>
  ),
  PageBreadcrumbs: () => null,
  PageSkeleton: () => <div data-testid="page-skeleton">Loading device…</div>,
  SkeletonRows: () => <div data-testid="rows-skeleton" />,
  Field: (props: { label: string; children?: JSX.Element }) => (
    <label>
      {props.label}
      {props.children}
    </label>
  ),
  ErrorText: () => null,
  QueryError: () => null,
  LinkButton: (props: { href: string; children?: JSX.Element }) => (
    <a href={props.href}>{props.children}</a>
  ),
  PlatformBadge: (props: { proto: string }) => <span>{props.proto}</span>,
  PlatformMark: (props: { proto: string }) => <span>{props.proto}</span>,
  PresenceDot: () => <span />,
  DevicePresenceBadge: () => <span />,
  devicePresence: () => ({ online: false }),
  formatDeviceDate: (value: string) => value,
  formatDate: (value: string) => value,
  relativeTime: (value: string) => value,
  usePresenceNow: () => () => Date.now(),
};

const MdmTable = (props: {
  rows?: ReadonlyArray<{ id: string; name?: string }>;
  loading?: boolean;
  empty?: JSX.Element;
}) => (
  <div data-testid="devices-table" data-loading={props.loading ? "true" : "false"}>
    {props.loading
      ? "Loading rows…"
      : (props.rows?.length ?? 0) > 0
        ? props.rows!.map((row) => <div>{row.name}</div>)
        : props.empty}
  </div>
);

const dialogParts = {
  Dialog: (props: { open?: boolean; children?: JSX.Element }) => (
    <>{props.open ? <div role="dialog">{props.children}</div> : null}</>
  ),
  DialogContent: (props: { children?: JSX.Element }) => <div>{props.children}</div>,
  DialogDescription: (props: { children?: JSX.Element }) => <p>{props.children}</p>,
  DialogFooter: (props: { children?: JSX.Element }) => <footer>{props.children}</footer>,
  DialogHeader: (props: { children?: JSX.Element }) => <header>{props.children}</header>,
  DialogTitle: (props: { children?: JSX.Element }) => <h2>{props.children}</h2>,
};

const sheetParts = {
  Sheet: dialogParts.Dialog,
  SheetContent: dialogParts.DialogContent,
  SheetDescription: dialogParts.DialogDescription,
  SheetFooter: dialogParts.DialogFooter,
  SheetHeader: dialogParts.DialogHeader,
  SheetTitle: dialogParts.DialogTitle,
};

const tooltipParts = {
  Tooltip: (props: { children?: JSX.Element }) => <>{props.children}</>,
  TooltipTrigger: (props: { children?: JSX.Element }) => <>{props.children}</>,
  TooltipContent: (props: { children?: JSX.Element }) => <>{props.children}</>,
};

/** Dependencies are injected through context, not by intercepting modules. */
const makeDeps = (): DevicePageDeps =>
  asFake<DevicePageDeps>({
    router: {
      useParams: () => params,
      useSearchParams: () => [() => ({}), () => undefined],
      useNavigate: () => recorder(),
    },
    preloadPage: () => [],
    queryClient: { ensureQueryData: recorder() },
    permissions: {
      useCan: () => ({ can: () => true, canAny: () => true, canAll: () => true }),
      ReadOnlyNotice: (props: { children?: JSX.Element }) => <div>{props.children}</div>,
    },
    unsavedChanges: {
      useUnsavedChanges: () => ({ prompt: null, confirm: (run: () => void) => run() }),
    },
    toast: { success: recorder(), error: recorder(), warning: recorder() },
    common,
    table: { MdmTable, MdmServerTable: MdmTable },
    hoverCard: (props: { href: string; children?: JSX.Element }) => (
      <a href={props.href}>{props.children}</a>
    ),
    entityActions: () => null,
    queryBuilder: { DeviceQueryBuilder: () => null },
    handover: {
      DeviceHandoverDialog: () => null,
      deviceHandoverSecretSummary: (kinds: ReadonlyArray<string>) => kinds.join(", "),
    },
    markdown: () => null,
    softwareUpdate: { SoftwareUpdateTag: () => null },
    osCompliance: () => null,
    dialog: dialogParts,
    sheet: sheetParts,
    tooltip: tooltipParts,
    enterprise: {
      ...realEnterprise,
      get: api.getDevice,
      searchDevices: api.searchDevices,
      list: api.list,
      deviceHandoverImpact: api.deviceHandoverImpact,
      listDeviceCommands: api.listDeviceCommands,
      getDeviceHealth: api.getDeviceHealth,
      getDeviceActivity: api.getDeviceActivity,
      getDeviceWindowsSecurity: api.getDeviceWindowsSecurity,
      listDeviceDiagnostics: api.listDeviceDiagnostics,
      listWindowsFailures: api.listWindowsFailures,
      listAttributes: api.listAttributes,
      listDeviceAttributeCollection: api.listDeviceAttributeCollection,
      listDirectory: api.listDirectory,
      searchUsers: api.searchUsers,
      searchGroups: async () => {
        const result = await api.list();

        return {
          groups: result.rows,
          total: result.rows.length,
        } as Awaited<ReturnType<typeof realEnterprise.searchGroups>>;
      },
      getDeviceUsers: api.getDeviceUsers,
      listDeviceAppleUsers: api.listDeviceAppleUsers,
      getAppleBusinessManager: api.getAppleBusinessManager,
      getAbmDevice: api.getAbmDevice,
      getDeviceEffectivePolicy: api.getDeviceEffectivePolicy,
      listDeviceApplications: api.listDeviceApplications,
      getDeviceRestrictedSoftware: api.getDeviceRestrictedSoftware,
      saveGroup: api.saveGroup,
    },
    decodeDeviceRow: (data: unknown) =>
      Option.getOrUndefined(Schema.decodeUnknownOption(DeviceRow)(data)),
    enterpriseQueries: {
      ...realEnterpriseQueries,
      deviceSecurity: (tenantId: string | undefined, id: string | undefined) =>
        settled(enterpriseKeys.deviceSecurity(tenantId, id), {
          deviceId: id ?? "",
          deviceName: "Test device",
          platform: "apple",
          capability: "unsupported",
          capabilityDetail: "Fixture has no endpoint-protection report.",
          required: false,
          posture: "unprotected" as const,
          postureDetail: "No endpoint-protection agent has reported.",
          agent: null,
          products: [],
          events: [],
        }),
      entraCompliancePreview: (
        tenantId: string | undefined,
        deviceId?: string,
        page?: { readonly limit?: number; readonly offset?: number },
      ) =>
        settled(enterpriseKeys.entraCompliancePreview(tenantId, deviceId, page), {
          generatedAt: at,
          truncated: false,
          devices: [],
        }),
      searchDevices: (
        tenantId: string | undefined,
        query: Parameters<typeof realEnterpriseQueries.searchDevices>[1] = {},
      ) => ({
        // Keep the production key, initial page and next-page math; only the
        // network call is replaced with the page's fake API.
        ...realEnterpriseQueries.searchDevices(tenantId, query),
        queryFn: ({ pageParam }: { pageParam: number }) =>
          api.searchDevices(tenantId, { ...query, offset: pageParam }),
      }),
      list: (tenantId: string | undefined, entity: Parameters<typeof enterpriseKeys.list>[1]) =>
        settled(enterpriseKeys.list(tenantId, entity), { rows: [] }),
      attributes: (tenantId: string | undefined) =>
        settled(enterpriseKeys.attributes(tenantId), { rows: [] }),
      deviceUsers: (tenantId: string | undefined, deviceId: string | undefined) =>
        settled(enterpriseKeys.deviceUsers(tenantId, deviceId), { users: [] }),
      directory: (tenantId: string | undefined) =>
        settled(enterpriseKeys.directory(tenantId), { users: [], groups: [] }),
      vppAssignments: (tenantId: string | undefined) =>
        settled(enterpriseKeys.vppAssignments(tenantId), {
          assignments: [
            {
              deviceId: "dv_device-apple",
              serial: "SERIAL-apple",
              adamId: "361309726",
              state: "assigned",
              eventId: null,
              lastError: null,
              updatedAt: at,
            },
          ],
          userAssignments: [],
        }),
      searchUsers: (
        tenantId: string | undefined,
        query: Parameters<typeof realEnterpriseQueries.searchUsers>[1] = {},
      ) => ({
        ...realEnterpriseQueries.searchUsers(tenantId, query),
        queryFn: async () => api.searchUsers(tenantId, query),
      }),
      deviceAppleUsers: (tenantId: string | undefined, deviceId: string | undefined) =>
        settled(enterpriseKeys.deviceAppleUsers(tenantId, deviceId), {
          users: [],
          enrollmentMode: "device",
        }),
      deviceWindowsFailures: (tenantId: string | undefined, deviceId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.windowsFailures(tenantId, deviceId),
          queryFn: () => api.listWindowsFailures(tenantId, { deviceId, limit: 5 }),
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceHealth: (tenantId: string | undefined, deviceId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.deviceHealth(tenantId, deviceId),
          queryFn: () => api.getDeviceHealth(tenantId, deviceId),
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceActivity: (tenantId: string | undefined, deviceId: string | undefined) =>
        infiniteQueryOptions({
          queryKey: enterpriseKeys.deviceActivity(tenantId, deviceId),
          queryFn: () => api.getDeviceActivity(tenantId, deviceId),
          initialPageParam: undefined as string | undefined,
          getNextPageParam: () => undefined,
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceCommands: (tenantId: string | undefined, deviceId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.deviceCommands(tenantId, deviceId),
          queryFn: () => api.listDeviceCommands(tenantId, deviceId),
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceWindowsSecurity: (tenantId: string | undefined, deviceId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.deviceWindowsSecurity(tenantId, deviceId),
          queryFn: () => api.getDeviceWindowsSecurity(tenantId, deviceId),
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceWindowsDiagnostics: (tenantId: string | undefined, deviceId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.deviceWindowsDiagnostics(tenantId, deviceId),
          queryFn: () => api.listDeviceDiagnostics(tenantId, deviceId),
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceAttributeCollection: (tenantId: string | undefined, deviceId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.deviceAttributeCollection(tenantId, deviceId),
          queryFn: () => api.listDeviceAttributeCollection(tenantId, deviceId),
          enabled: Boolean(tenantId && deviceId),
        }),
      deviceEffectivePolicy: (tenantId: string | undefined, deviceId: string | undefined) =>
        settled(enterpriseKeys.deviceEffectivePolicy(tenantId, deviceId), {
          deviceId: deviceId ?? "",
          configurations: [],
          policies: [],
          overridden: [],
          exclusions: [],
        }),
      deviceApplications: (tenantId: string | undefined, deviceId: string | undefined) =>
        settled(enterpriseKeys.deviceApplications(tenantId, deviceId), { applications: [] }),
      deviceRestrictedSoftware: (tenantId: string | undefined, deviceId: string | undefined) =>
        settled(enterpriseKeys.deviceRestrictedSoftware(tenantId, deviceId), {
          violations: [],
          rules: [],
        }),
      abmDevice: (tenantId: string | undefined, serial: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.abmDevice(tenantId, serial),
          queryFn: api.getAbmDevice,
          enabled: Boolean(tenantId && serial),
        }),
      abm: (tenantId: string | undefined) =>
        queryOptions({
          queryKey: enterpriseKeys.abm(tenantId),
          queryFn: () => api.getAppleBusinessManager(tenantId),
          enabled: Boolean(tenantId),
        }),
    },
  });

const deferred = <A,>() => {
  let resolve!: (value: A) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<A>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });

  return { promise, resolve, reject };
};

const makeClient = () =>
  new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: Number.POSITIVE_INFINITY },
    },
  });

const cleanups: Array<() => void> = [];

const mount = (node: () => JSX.Element, client: QueryClient, deps: DevicePageDeps = makeDeps()) => {
  cleanups.push(() => {
    dispose();
    client.clear();
  });

  const host = document.createElement("div");
  document.body.append(host);
  const dispose = render(
    () => (
      <QueryClientProvider client={client}>
        <DevicePageDepsProvider value={deps}>{node()}</DevicePageDepsProvider>
      </QueryClientProvider>
    ),
    host,
  );

  return { host, dispose };
};

const seedDeviceSummary = (client: QueryClient, row: DeviceRow) => {
  client.setQueryData(enterpriseKeys.entitySummary(params.tenantId, "device", row.id), {
    tenantId: params.tenantId,
    entity: "device",
    id: row.id,
    row,
  });
};

const textButton = (host: HTMLElement, label: string) =>
  [...host.querySelectorAll("button")].find((button) => button.textContent?.trim() === label);

beforeEach(() => {
  params = { tenantId: "tenant-1", deviceId: "dv_device-1" };
  api = makeApi();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.replaceChildren();
});

describe("device detail async boundary", () => {
  it("paints the cached placeholder heading while health is pending", async () => {
    params.deviceId = "dv_placeholder-health";
    const placeholder: DeviceRow = {
      id: DeviceId.fromParam(params.deviceId),
      proto: "apple",
      name: "Cached health MacBook",
      serial: "CACHED-HEALTH",
      status: "enrolled",
      enrolledAt: at,
      lastSeenAt: at,
      actions: ["sync"],
    };
    const deviceResponse = deferred<DeviceRow>();
    const healthResponse = deferred<{
      health: { level: string; reasons: never[]; lastSeenAt: string; stale: boolean };
      declarations: never[];
      certificates: never[];
      managedCertificates: never[];
      push: { configured: boolean; consecutiveFailures: number; invalidToken: boolean };
    }>();
    api.getDevice.mockReturnValue(deviceResponse.promise);
    api.getDeviceHealth.mockReturnValue(healthResponse.promise);
    const client = makeClient();
    seedDeviceSummary(client, placeholder);
    const { host } = mount(() => <DeviceDetailPage />, client);

    await vi.waitFor(() => {
      expect(host.querySelector("h1")?.textContent).toBe(placeholder.name);
    });
    expect(host.querySelector('[data-testid="page-skeleton"]')).toBeNull();
    expect(host.textContent).toContain("Health");

    healthResponse.resolve({
      health: { level: "healthy", reasons: [], lastSeenAt: at, stale: false },
      declarations: [],
      certificates: [],
      managedCertificates: [],
      push: { configured: false, consecutiveFailures: 0, invalidToken: false },
    });
    deviceResponse.resolve({ ...placeholder, name: "Authoritative health MacBook" });
    flush();

    await vi.waitFor(() => {
      expect(host.querySelector("h1")?.textContent).toBe("Authoritative health MacBook");
    });
  });

  it("reports an ABM render failure instead of claiming the serial is absent", async () => {
    params.deviceId = "dv_abm-render-error";
    const device: DeviceRow = {
      id: DeviceId.fromParam(params.deviceId),
      proto: "apple",
      name: "Broken ABM Mac",
      serial: "ABM-RENDER-1",
      status: "enrolled",
      enrolledAt: at,
      lastSeenAt: at,
      actions: ["sync"],
    };

    api.getDevice.mockResolvedValue(device);
    api.getAppleBusinessManager.mockResolvedValue({
      configured: true,
      status: "active",
      deviceCount: 1,
      assignedCount: 1,
    });
    // A null enrollment state makes the panel throw while formatting it.
    api.getAbmDevice.mockResolvedValue({
      serial: device.serial,
      enrollmentState: null,
      profileStatus: "ASSIGNED",
      deviceFamily: "Mac",
      os: "macOS",
      assignedProfileUuid: null,
      assignedServerId: null,
      lastSeenAt: at,
    });

    const client = makeClient();
    const { host } = mount(() => <DeviceDetailPage />, client);

    await vi.waitFor(() => {
      expect(host.textContent).toContain("Error ID");
      expect(host.textContent).toContain("ERR-");
    });

    expect(host.textContent).not.toContain("not in the tenant's Apple Business Manager inventory");
  });

  it("keeps a cached list placeholder read-only until authoritative detail arrives", async () => {
    params.deviceId = "dv_placeholder-apple";
    const placeholder: DeviceRow = {
      id: DeviceId.fromParam(params.deviceId),
      proto: "apple",
      name: "Cached MacBook",
      serial: "CACHED-MAC",
      status: "enrolled",
      enrolledAt: at,
      lastSeenAt: at,
      actions: ["sync"],
    };
    const pending = deferred<DeviceRow>();
    const authoritative = {
      ...placeholder,
      name: "Authoritative MacBook",
      serial: "AUTHORITATIVE-SERIAL",
    };
    api.getDevice.mockReturnValue(pending.promise);
    api.searchDevices.mockResolvedValue({ devices: [{ ...authoritative, groups: [] }], total: 1 });
    const client = makeClient();
    seedDeviceSummary(client, placeholder);
    const { host } = mount(() => <DeviceDetailPage />, client);

    await vi.waitFor(() => {
      expect(host.querySelector("h1")?.textContent).toBe(placeholder.name);
    });
    expect(host.querySelector('[aria-label="Edit device details"]')).toBeNull();
    expect(host.querySelector('[aria-label="Sync device now"]')).toBeNull();

    textButton(host, "Scope")!.click();
    flush();
    expect(api.searchDevices).not.toHaveBeenCalled();

    pending.resolve(authoritative);
    flush();

    await vi.waitFor(() => {
      expect(host.querySelector("h1")?.textContent).toBe("Authoritative MacBook");
      expect(host.querySelector('[aria-label="Edit device details"]')).not.toBeNull();
      expect(host.querySelector('[aria-label="Sync device now"]')).not.toBeNull();
    });
    await vi.waitFor(() => {
      expect(api.searchDevices).toHaveBeenCalledWith(params.tenantId, {
        q: "AUTHORITATIVE-SERIAL",
        limit: 200,
      });
    });
  });

  it("serializes membership mutations and rolls back deferred or fast rejections", async () => {
    params.deviceId = "dv_membership-device";
    const row: DeviceRow = {
      id: DeviceId.fromParam(params.deviceId),
      proto: "apple",
      name: "Membership MacBook",
      serial: "MEMBERSHIP-SERIAL",
      status: "enrolled",
      enrolledAt: at,
      lastSeenAt: at,
      actions: ["sync"],
      groups: [{ id: GroupId.fromParam("gr_group-existing"), name: "Existing group" }],
    };
    api.getDevice.mockResolvedValue(row);
    api.searchDevices.mockResolvedValue({ devices: [row], total: 1 });
    api.list.mockResolvedValue({
      rows: [
        {
          id: GroupId.fromParam("gr_group-existing"),
          name: "Existing group",
          kind: "manual",
          createdAt: at,
          updatedAt: at,
        },
        {
          id: "group-new",
          name: "New group",
          kind: "manual",
          createdAt: at,
          updatedAt: at,
        },
        {
          id: "group-other",
          name: "Other group",
          kind: "manual",
          createdAt: at,
          updatedAt: at,
        },
      ],
      total: 3,
    });
    const client = makeClient();
    const { host } = mount(() => <DeviceDetailPage />, client);

    await vi.waitFor(() => {
      expect(host.querySelector('[aria-label="Sync device now"]')).not.toBeNull();
    });
    flush();
    textButton(host, "Scope")!.click();
    flush();
    await vi.waitFor(() => expect(host.textContent).toContain("Effective policy"));
    await vi.waitFor(() => {
      expect(api.searchDevices).toHaveBeenCalledWith(params.tenantId, {
        q: "MEMBERSHIP-SERIAL",
        limit: 200,
      });
    });
    await vi.waitFor(() => {
      expect(host.querySelector('a[href$="/groups/gr_group-existing"]')).not.toBeNull();
      expect(host.querySelector<HTMLSelectElement>("#device-group-select")).not.toBeNull();
    });

    const add = deferred<unknown>();
    api.saveGroup.mockReturnValueOnce(add.promise);
    const select = host.querySelector<HTMLSelectElement>("#device-group-select")!;
    select.value = "group-new";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    flush();
    const addButton = textButton(host, "Add")!;
    addButton.click();

    await vi.waitFor(() => expect(api.saveGroup).toHaveBeenCalledTimes(1));
    await vi.waitFor(() => {
      expect(host.querySelector('a[href$="/groups/group-new"]')).not.toBeNull();
    });
    await vi.waitFor(() => {
      const pendingAdd = textButton(host, "Adding…") ?? textButton(host, "Add");
      expect(pendingAdd?.disabled).toBe(true);
      expect(textButton(host, "Remove")?.disabled).toBe(true);
    });
    textButton(host, "Remove")!.click();
    expect(api.saveGroup).toHaveBeenCalledTimes(1);

    add.reject(new Error("add rejected"));
    flush();
    await vi.waitFor(() => {
      expect(host.querySelector('a[href$="/groups/group-new"]')).toBeNull();
      expect(host.querySelector('a[href$="/groups/gr_group-existing"]')).not.toBeNull();
      expect(textButton(host, "Add")?.disabled).toBe(false);
    });

    const remove = deferred<unknown>();
    api.saveGroup.mockReturnValueOnce(remove.promise);
    textButton(host, "Remove")!.click();

    await vi.waitFor(() => {
      expect(host.querySelector('a[href$="/groups/gr_group-existing"]')).toBeNull();
    });
    await vi.waitFor(() => expect(textButton(host, "Add")!.disabled).toBe(true));
    textButton(host, "Add")!.click();
    expect(api.saveGroup).toHaveBeenCalledTimes(2);

    remove.reject(new Error("remove rejected"));
    flush();
    await vi.waitFor(() => {
      expect(host.querySelector('a[href$="/groups/gr_group-existing"]')).not.toBeNull();
    });

    let optimisticBeforeRequest = false;
    const membershipKey = [
      ...enterpriseKeys.item(params.tenantId, "device", params.deviceId),
      "groups",
      "MEMBERSHIP-SERIAL",
    ] as const;
    // The two deferred calls above used one-shot return values; the recorder's
    // persistent implementation now handles this final, fast rejection.
    api.saveGroup.mockImplementation(() => {
      const current = client.getQueryData<{
        groups: ReadonlyArray<{ id: string }>;
      }>(membershipKey);
      optimisticBeforeRequest = Boolean(current?.groups.some((group) => group.id === "group-new"));

      return Promise.reject(new Error("fast rejection"));
    });
    textButton(host, "Add")!.click();

    await vi.waitFor(() => {
      expect(host.querySelector('a[href$="/groups/group-new"]')).toBeNull();
      expect(host.querySelector('a[href$="/groups/gr_group-existing"]')).not.toBeNull();
    });
    expect(optimisticBeforeRequest).toBe(true);
  });

  it("decodes the device row once per query version", async () => {
    params.deviceId = "dv_decode-count";
    const device: DeviceRow = {
      id: DeviceId.fromParam(params.deviceId),
      proto: "apple",
      name: "Decode counter",
      serial: "DECODE-COUNT",
      status: "enrolled",
      enrolledAt: at,
      lastSeenAt: at,
      actions: ["sync"],
    };

    api.getDevice.mockResolvedValue(device);
    const client = makeClient();
    let decodes = 0;
    const deps: DevicePageDeps = {
      ...makeDeps(),
      decodeDeviceRow: (data: unknown) => {
        decodes += 1;

        return Option.getOrUndefined(Schema.decodeUnknownOption(DeviceRow)(data));
      },
    };
    const { host } = mount(() => <DeviceDetailPage />, client, deps);

    await vi.waitFor(() => {
      expect(host.querySelector("h1")?.textContent).toBe(device.name);
    });
    flush();
    const afterSettle = decodes;
    expect(afterSettle).toBeGreaterThan(0);

    // Re-rendering the page reads the memoised row: no new decode.
    textButton(host, "Scope")!.click();
    flush();
    await vi.waitFor(() => expect(host.textContent).toContain("Effective policy"));
    expect(decodes).toBe(afterSettle);

    // A cache write is a new query version, so the row decodes again once.
    client.setQueryData(enterpriseKeys.item(params.tenantId, "device", params.deviceId), {
      ...device,
      name: "Decode counter v2",
    });
    flush();
    await vi.waitFor(() => {
      expect(host.querySelector("h1")?.textContent).toBe("Decode counter v2");
    });

    const afterUpdate = decodes;
    expect(afterUpdate).toBeGreaterThan(afterSettle);
    flush();
    expect(decodes).toBe(afterUpdate);
  });

  it("re-renders nested apple state when the query store updates in place", async () => {
    params.deviceId = "dv_apple-nested";
    const localAccount = (username: string, isManaged: boolean) => ({
      username,
      fullName: username === "alice" ? "Alice" : "Bob",
      isManaged,
      isAdmin: !isManaged,
      lastSeenAt: at,
      reportedAt: at,
    });
    const appleState = (username: string, isManaged: boolean) => ({
      localAccounts: [localAccount(username, isManaged)],
      localAccountsUpdatedAt: at,
    });
    const device: DeviceRow = {
      id: DeviceId.fromParam(params.deviceId),
      proto: "apple",
      name: "Nested Apple Mac",
      serial: "NESTED-APPLE",
      status: "enrolled",
      enrolledAt: at,
      lastSeenAt: at,
      actions: ["sync", "refresh-local-accounts"],
      apple: appleState("alice", true),
    };

    api.getDevice.mockResolvedValue(device);
    const client = makeClient();
    const { host } = mount(() => <DeviceDetailPage />, client);

    await vi.waitFor(() => expect(host.textContent).toContain("alice"));

    // TanStack reconciles this write into the existing projection proxies: the
    // root and nested identities stay the same while the contents change.
    client.setQueryData(enterpriseKeys.item(params.tenantId, "device", params.deviceId), {
      ...device,
      apple: appleState("bob", false),
    });
    flush();

    await vi.waitFor(() => {
      expect(host.textContent).toContain("bob");
      expect(host.textContent).not.toContain("alice");
    });
  });

  const platforms = [
    {
      proto: "apple",
      name: "Alice's MacBook",
      actions: ["sync", "lock", "wipe", "start-lost-mode"],
      actionLabel: "Start lost mode",
    },
    {
      proto: "win",
      name: "Windows workstation",
      actions: ["sync", "lock", "wipe", "restart"],
      actionLabel: "Restart",
    },
    {
      proto: "android",
      name: "Android work phone",
      actions: ["sync", "lock", "wipe", "relinquish-ownership"],
      actionLabel: "Relinquish ownership",
    },
  ] as const;

  for (const platform of platforms) {
    it(`renders ${platform.proto} inventory, health, Scope, editing and allowed actions after a pending read`, async () => {
      params.deviceId = `dv_device-${platform.proto}`;
      const pending = deferred<DeviceRow>();
      api.getDevice.mockReturnValue(pending.promise);
      const client = makeClient();
      const { host } = mount(() => <DeviceDetailPage />, client);

      await vi.waitFor(() => expect(api.getDevice).toHaveBeenCalledOnce());
      expect(host.querySelector('[data-testid="page-skeleton"]')).not.toBeNull();
      expect(host.textContent).not.toContain("Check your details");

      pending.resolve({
        id: DeviceId.fromParam(params.deviceId),
        proto: platform.proto,
        name: platform.name,
        model: `${platform.proto} model`,
        serial: `SERIAL-${platform.proto}`,
        status: "enrolled",
        enrolledAt: at,
        lastSeenAt: at,
        actions: [...platform.actions],
      });
      flush();

      await vi.waitFor(() => {
        expect(host.querySelector("h1")?.textContent).toBe(platform.name);
        expect(host.querySelector('[aria-label="Edit device details"]')).not.toBeNull();
        expect(host.querySelector('[aria-label="Sync device now"]')).not.toBeNull();
      });
      expect(host.textContent).toContain("Device inventory");
      if (platform.proto === "apple") expect(host.textContent).toContain("Apps & Books licences");
      expect(host.textContent).toContain("Health");
      expect(host.textContent).toContain("Healthy");
      expect(host.textContent).toContain("Remote actions");
      expect(host.querySelector('[aria-label="Sync device now"]')).not.toBeNull();
      expect(host.querySelector('[aria-label="Edit device details"]')).not.toBeNull();
      expect(textButton(host, platform.actionLabel)).toBeDefined();

      host.querySelector<HTMLButtonElement>('[aria-label="Edit device details"]')!.click();
      flush();
      await vi.waitFor(() => expect(host.textContent).toContain("Edit device details"));

      const scope = textButton(host, "Scope");
      expect(scope).toBeDefined();
      scope!.click();
      flush();
      await vi.waitFor(() => {
        expect(host.textContent).toContain("Groups");
        expect(host.textContent).toContain("Effective policy");
      });
    });
  }
});

describe("Devices pending search", () => {
  it("keeps the heading and table skeleton visible until the held search settles", async () => {
    const pending = deferred<{ devices: DeviceRow[]; total: number }>();
    api.searchDevices.mockReturnValue(pending.promise);
    const client = makeClient();
    const { host } = mount(() => <DevicesPage />, client);

    await vi.waitFor(() => expect(api.searchDevices).toHaveBeenCalled());
    await vi.waitFor(() => {
      const pendingTable =
        host.querySelector('[data-testid="devices-table-skeleton"]') ??
        host.querySelector('[data-testid="devices-table"][data-loading="true"]');

      expect(pendingTable, host.innerHTML).not.toBeNull();
    });
    expect(host.querySelector("h1")?.textContent).toBe("Devices");
    expect(host.textContent).toContain("Loading rows…");
    expect(host.textContent).not.toContain("No devices");

    pending.resolve({ devices: [], total: 0 });
    flush();

    await vi.waitFor(() => {
      expect(host.querySelector('[data-testid="devices-table-skeleton"]')).toBeNull();
      expect(host.querySelector('[data-testid="devices-table"]')).not.toBeNull();
      expect(host.textContent).toContain("No devices");
    });
    expect(host.querySelector("h1")?.textContent).toBe("Devices");
  });
});
