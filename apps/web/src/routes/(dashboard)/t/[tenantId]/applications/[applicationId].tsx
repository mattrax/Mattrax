import { DeviceId, GroupId, InstallerId } from "@mattrax/crypto";
import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { Match, Option, Schema } from "effect";
import { ApplicationNode } from "@mattrax/enterprise-domain/client";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { Checkbox } from "@mattrax/ui";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import StaleWriteBanner from "~/components/stale-write-banner";
import { toast } from "~/components/toast";
import {
  ErrorText,
  Field,
  LinkButton,
  Page,
  PageHeader,
  Panel,
  PlatformBadge,
  QueryError,
} from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import PagedPicker, {
  PickerSelectionSummary,
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { Input, NativeSelect } from "@mattrax/ui";
import { CircleAlert } from "~/components/ui/app-icons";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import {
  applicationAssignmentDiff,
  applicationMetadataPatch,
  buildApplicationSaveRequest,
  installerDraft,
} from "~/lib/enterprise/application-save";
import type { ApplicationSaveDraft, InstallerDraft } from "~/lib/enterprise/application-save";
import type { ApplicationRow } from "@mattrax/enterprise-domain/client";
import {
  combineRestores,
  optimisticallyRemoveCollectionItems,
  optimisticallyUpdateCollection,
  optimisticUpdate,
} from "~/lib/optimistic";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { arrayBufferToBase64, selectFile } from "~/lib/upload-file";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { routes } from "~/lib/routes";
import { createStaleWriteGuard } from "~/lib/stale-write";
import { handleStaleWriteWithToast } from "~/lib/stale-write-toast";
import { createQueryVersion, memoizeByVersion } from "~/lib/decode-memo";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, applicationId } = args.params;

    if (!tenantId || !applicationId) return;

    return preloadPageWithPermissions(args, [
      {
        permission: "applications.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.application(tenantId, applicationId)),
      },
      {
        // The install action and licence card read the tenant's VPP pool.
        permission: "management.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.vpp(tenantId)),
      },
      {
        permission: "management.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.vppAssets(tenantId)),
      },
    ]);
  },
};

const textareaClass =
  "min-h-24 w-full rounded-lg border border-input bg-transparent px-2.5 py-2 text-sm text-foreground outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50 dark:bg-input/30";

type StorefrontDraft = {
  region: string;
  storeId: string;
};

const sourceLabel = (source: ApplicationNode["source"]) =>
  Match.value(source).pipe(
    Match.when("manifest", () => "Manifest URL"),
    Match.when("store", () => "App Store"),
    Match.orElse(() => "Uploaded file"),
  );

/** The installer row an unsaved draft should show once it is written to cache. */
const installerFromDraft = (
  draft: InstallerDraft,
  previous: ApplicationNode["installers"][number] | undefined,
): ApplicationNode["installers"][number] => ({
  ...previous,
  // The server owns installer ids; a draft without one gets a real placeholder
  // that the settled invalidation replaces.
  id: draft.id ? InstallerId.fromParam(draft.id) : (previous?.id ?? InstallerId.make()),
  platform: draft.platform,
  source: draft.source,
  bundleId: draft.bundleId || null,
  version: draft.version || null,
  manifestUrl: draft.manifestUrl || null,
  storeId: draft.storeId || null,
  minOsVersion: draft.minOsVersion || null,
  requiredCapability: draft.requiredCapability || null,
  windowsKind: draft.windowsKind || null,
  installCommand: draft.installCommand || null,
  uninstallCommand: draft.uninstallCommand || null,
  installContext: draft.platform === "win" ? draft.installContext : null,
  detectionRules: previous?.detectionRules ?? null,
  dependencies: draft.dependencies
    ? draft.dependencies
        .split("\n")
        .map((value) => value.trim())
        .filter(Boolean)
    : null,
  successReturnCodes: previous?.successReturnCodes ?? null,
  priority: Number(draft.priority) || 0,
});

const installButtonLabel = (input: {
  readonly pending: boolean;
  readonly viaVpp: boolean;
  readonly platform: "apple" | "win" | "android" | undefined;
}): string => {
  if (input.pending) return "Queueing…";

  if (input.viaVpp && input.platform === "apple") return "Install via VPP on assigned devices";

  switch (input.platform) {
    case "android":
      return "Push Android policy to assigned devices";
    default:
      return "Install on assigned devices";
  }
};

const identityFieldLabel = (platform: "apple" | "win" | "android" | undefined): string => {
  switch (platform) {
    case "android":
      return "Managed Google Play package";
    case "win":
      return "ProductCode / Package family name";
    default:
      return "Bundle / package ID";
  }
};

const installMechanismLabel = (platform: "apple" | "win" | "android" | undefined): string => {
  switch (platform) {
    case "win":
      return "EnterpriseDesktopAppManagement (MSI) or EnterpriseModernAppManagement (MSIX, Store)";
    case "android":
      return "Managed Google Play policy";
    default:
      return "InstallApplication / InstallEnterpriseApplication";
  }
};

const formatBytes = (value?: number | null) => {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";

  if (value < 1024) return `${value} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let amount = value / 1024;
  let unit = 0;

  while (amount >= 1024 && unit < units.length - 1) {
    amount /= 1024;
    unit++;
  }

  return `${amount.toFixed(amount >= 10 ? 0 : 1)} ${units[unit]}`;
};

/** Read secondary query data only after success so pending async values never throw during render. */
function settledQueryData<T>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined {
  return query.isSuccess ? query.data : undefined;
}

export default function ApplicationDetailPage() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("applications.write");
  const app = useQuery(() => enterpriseQueries.application(params.tenantId, params.applicationId));

  // Each assignment picker loads one bounded, searchable page when opened.
  // The application and its saved assignments are the only reads on mount.
  const [groupPickerOpen, setGroupPickerOpen] = createSignal(false);
  const [userGroupPickerOpen, setUserGroupPickerOpen] = createSignal(false);
  const [devicePickerOpen, setDevicePickerOpen] = createSignal(false);

  const [groupSearch, setGroupSearch] = createSignal("");
  const [userGroupSearch, setUserGroupSearch] = createSignal("");
  const [deviceSearch, setDeviceSearch] = createSignal("");
  const groupTerm = createDebouncedSignal(groupSearch);
  const userGroupTerm = createDebouncedSignal(userGroupSearch);
  const deviceTerm = createDebouncedSignal(deviceSearch);

  const groups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, { q: groupTerm(), limit: 50 }),
    enabled: writable() && groupPickerOpen(),
  }));

  const userGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDirectoryGroups(params.tenantId, {
      q: userGroupTerm(),
      limit: 50,
    }),
    enabled: writable() && userGroupPickerOpen(),
  }));

  const devices = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDevices(params.tenantId, {
      q: deviceTerm(),
      view: "options",
      limit: 50,
    }),
    enabled: writable() && devicePickerOpen(),
  }));

  const groupOptions = createMemo(() =>
    (groups.isSuccess ? groups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({ id: group.id, name: group.name, badge: group.kind })),
    ),
  );

  const userGroupOptions = createMemo(() =>
    (userGroups.isSuccess ? userGroups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({
        id: group.id,
        name: group.name,
        detail: `${group.memberCount} member${group.memberCount === 1 ? "" : "s"}`,
        badge: group.source,
      })),
    ),
  );

  const deviceOptions = createMemo(() =>
    (devices.isSuccess ? devices.data.pages : []).flatMap((page) =>
      page.devices.map((device) => ({
        id: device.id,
        name: device.name,
        detail: device.serial ?? undefined,
        badge: device.proto,
      })),
    ),
  );

  const groupIndex = createPickerOptionIndex();
  const userGroupIndex = createPickerOptionIndex();
  const deviceIndex = createPickerOptionIndex();

  createEffect(
    () => groupOptions(),
    (options) => {
      groupIndex.remember(options);
    },
  );
  createEffect(
    () => userGroupOptions(),
    (options) => {
      userGroupIndex.remember(options);
    },
  );
  createEffect(
    () => deviceOptions(),
    (options) => {
      deviceIndex.remember(options);
    },
  );

  const vpp = useQuery(() => enterpriseQueries.vpp(params.tenantId));
  const vppAssets = useQuery(() => enterpriseQueries.vppAssets(params.tenantId));
  const vppAssignments = useQuery(() => enterpriseQueries.vppAssignments(params.tenantId));
  const directory = useQuery(() => enterpriseQueries.directory(params.tenantId));

  // The query's data proxy keeps its identity across responses, so decode by
  // the query's update counter rather than identity. Kept per component so
  // another application page cannot reuse a stale decode.
  const decodeApplication = memoizeByVersion(
    createQueryVersion(
      queryClient,
      enterpriseKeys.application(params.tenantId, params.applicationId),
    ),
    (data: unknown) => Option.getOrUndefined(Schema.decodeUnknownOption(ApplicationNode)(data)),
  );
  const row = () => decodeApplication(settledQueryData(app));
  // A storefront-only app has no bundle id, so the compliance query is
  // disabled. Solid Query suspends a disabled query with no data forever;
  // the placeholder keeps the licence card empty instead of the route stuck.
  const compliance = useQuery(() => ({
    ...enterpriseQueries.applicationCompliance(params.tenantId, row()?.bundleId ?? ""),
    placeholderData: { application: null, licence: null },
  }));
  const guard = createStaleWriteGuard(() => row()?.updatedAt);
  /** Bumped after our own save and by "Reload latest" to reseed the form. */
  const [seedEpoch, setSeedEpoch] = createSignal(0);

  const [name, setName] = createSignal("");
  const [bundleId, setBundleId] = createSignal("");
  const [version, setVersion] = createSignal("");
  const [removeOnUnassign, setRemoveOnUnassign] = createSignal(false);
  const [installers, setInstallers] = createSignal<InstallerDraft[]>([]);
  const [storefronts, setStorefronts] = createSignal<StorefrontDraft[]>([]);
  const [storefrontNotice, setStorefrontNotice] = createSignal<string | null>(null);
  const [confirmUnlink, setConfirmUnlink] = createSignal(false);
  const [notes, setNotes] = createSignal("");
  const [selfServiceDescription, setSelfServiceDescription] = createSignal("");
  const [groupIds, setGroupIds] = createSignal<Set<string>>(new Set());
  const [userGroupIds, setUserGroupIds] = createSignal<Set<string>>(new Set());
  const [deviceIds, setDeviceIds] = createSignal<Set<string>>(new Set());
  const [vppUserIds, setVppUserIds] = createSignal<Set<string>>(new Set());

  const groupPickerOptions = createMemo(() =>
    mergePickerOptions(groupOptions(), groupIds(), groupIndex.known()),
  );
  const userGroupPickerOptions = createMemo(() =>
    mergePickerOptions(userGroupOptions(), userGroupIds(), userGroupIndex.known()),
  );
  const devicePickerOptions = createMemo(() =>
    mergePickerOptions(deviceOptions(), deviceIds(), deviceIndex.known()),
  );

  // The saved assignments are part of the application payload, so an assigned
  // row keeps its name even when the current page or search excludes it.
  createEffect(
    () => row(),
    (value) => {
      if (!value) return;
      groupIndex.remember(value.groups.map((group) => ({ id: group.id, name: group.name })));
      userGroupIndex.remember(
        value.userGroups.map((group) => ({ id: group.id, name: group.name })),
      );
      deviceIndex.remember(value.devices.map((device) => ({ id: device.id, name: device.name })));
    },
  );
  const [message, setMessage] = createSignal<string | null>(null);

  createEffect(
    // Seed per application, and again after our own save (which assigns ids to
    // newly created installers) or an explicit reload. A refetch caused by a
    // 412 must leave the draft alone.
    () => `${row()?.id ?? ""}:${seedEpoch()}`,
    () => {
      const value = row();

      if (!value) return;
      setName(value.name);
      setBundleId(value.bundleId ?? "");
      setVersion(value.version ?? "");
      setRemoveOnUnassign(value.removeOnUnassign ?? false);
      setInstallers(value.installers.map(installerDraft));
      setStorefronts(
        value.storefronts.map((storefront) => ({
          region: storefront.region,
          storeId: storefront.storeId ?? "",
        })),
      );
      setNotes(value.notes ?? "");
      setSelfServiceDescription(value.selfServiceDescription ?? "");
      setGroupIds(new Set(value.groups.map((group) => group.id)));
      setUserGroupIds(new Set(value.userGroups.map((group) => group.id)));
      setDeviceIds(new Set(value.devices.map((device) => device.id)));
    },
  );

  /**
   * Refetch the record and return the version the server just confirmed.
   *
   * Reading `row()` after this resolves is not enough: the query cache has the
   * new body, but Solid's projection can still expose the previous value for a
   * tick, which would arm the next save with the pre-refresh `updatedAt` and
   * lose the precondition check. Returning the fetched timestamp gives callers
   * a value that cannot lag behind the network.
   */
  const invalidate = async () => {
    const latest = await qc
      .fetchQuery({
        ...enterpriseQueries.application(params.tenantId, params.applicationId),
        staleTime: 0,
      })
      // A refresh that cannot be fetched must not turn an already-successful
      // save into an error; the guard falls back to the reactive row.
      .catch(() => undefined);
    await qc.invalidateQueries({ queryKey: enterpriseKeys.applications(params.tenantId) });
    await qc.invalidateQueries({
      queryKey: enterpriseKeys.entitySearchPrefix(params.tenantId, "application"),
    });

    // A one-off snapshot decode, outside the version cache: the reactive row
    // may not have seen the cache write that just landed.
    return Option.getOrUndefined(Schema.decodeUnknownOption(ApplicationNode)(latest))?.updatedAt;
  };

  /** Group relations for the checkboxes, named from the loaded rows and detail. */
  const optimisticGroups = () => {
    const names = new Map(groupIndex.known());

    for (const group of row()?.groups ?? [])
      if (!names.has(group.id)) names.set(group.id, { id: group.id, name: group.name });

    return [...groupIds()].map((id) => ({
      id: GroupId.fromParam(id),
      name: names.get(GroupId.fromParam(id))?.name ?? id,
    }));
  };

  /** Directory group relations for the checkboxes, named from loaded rows and detail. */
  const optimisticUserGroups = () => {
    const names = new Map(userGroupIndex.known());

    for (const group of row()?.userGroups ?? [])
      if (!names.has(group.id)) names.set(group.id, { id: group.id, name: group.name });

    return [...userGroupIds()].map((id) => ({
      id: GroupId.fromParam(id),
      name: names.get(GroupId.fromParam(id))?.name ?? id,
    }));
  };

  /** Device relations for the checkboxes, named from loaded rows and detail. */
  const optimisticDevices = () => {
    const names = new Map(deviceIndex.known());

    for (const device of row()?.devices ?? [])
      if (!names.has(device.id)) names.set(device.id, { id: device.id, name: device.name });

    return [...deviceIds()].map((id) => ({
      id: DeviceId.fromParam(id),
      name: names.get(DeviceId.fromParam(id))?.name ?? id,
    }));
  };

  let savedThisRun = false;

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async (draft: ApplicationSaveDraft) => {
      // Clicking save on an unchanged draft must not bump the row version.
      if (!draft.metadataPatch && !draft.assignmentPatch) return;

      // One request writes the metadata, installers and assignments in one
      // transaction, so a failure cannot leave the application half-saved.
      await enterprise.saveApplication(
        params.tenantId,
        params.applicationId,
        buildApplicationSaveRequest(draft),
      );
    },
    onMutate: async (draft: ApplicationSaveDraft) => {
      const restores = await Promise.all([
        optimisticUpdate<ApplicationNode>(
          qc,
          enterpriseKeys.application(params.tenantId, params.applicationId),
          (current) => ({
            ...current,
            name: draft.name,
            notes: draft.notes,
            selfServiceDescription: draft.selfServiceDescription,
            removeOnUnassign: draft.removeOnUnassign,
            installers: draft.installers.map((installer) =>
              installerFromDraft(
                installer,
                current.installers.find((existing) => existing.id === installer.id),
              ),
            ),
            groups: draft.groups,
            userGroups: draft.userGroups,
            devices: draft.devices,
            groupsCount: draft.groups.length,
            devicesCount: draft.devices.length,
          }),
        ),
        optimisticallyUpdateCollection(
          qc,
          enterpriseKeys.applications(params.tenantId),
          "applications",
          (rows: ApplicationRow[]) =>
            rows.map((row) =>
              row.id === params.applicationId
                ? {
                    ...row,
                    name: draft.name,
                    groupsCount: draft.groups.length,
                    devicesCount: draft.devices.length,
                  }
                : row,
            ),
        ),
      ]);

      return combineRestores(restores);
    },
    onSuccess: () => {
      guard.markSaved();
      savedThisRun = true;
      setMessage("Application and assignments saved.");
    },
    onError: (error, _variables, restore) => {
      restore?.();

      if (handleStaleWriteWithToast(error, { reload: invalidate })) {
        // Keep every field and installer as typed; the banner resolves the
        // conflict explicitly.
        guard.markConflict();
        setMessage(null);

        return;
      }

      toast.error("Could not save the application", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
    onSettled: async () => {
      await invalidate();

      if (savedThisRun) {
        savedThisRun = false;
        setSeedEpoch((value) => value + 1);
      }
    },
  }));

  const saveDraft = () => {
    const current = row();

    if (!current) return;

    const draft = {
      name: name(),
      notes: notes() || null,
      selfServiceDescription: selfServiceDescription() || null,
      removeOnUnassign: removeOnUnassign(),
      expectedUpdatedAt: guard.expectedUpdatedAt(),
      installers: installers().map((installer) => ({ ...installer })),
      groups: optimisticGroups(),
      userGroups: optimisticUserGroups(),
      devices: optimisticDevices(),
    };

    save.mutate({
      ...draft,
      metadataPatch: applicationMetadataPatch(current, draft),
      assignmentPatch: applicationAssignmentDiff(current, {
        groups: groupIds(),
        userGroups: userGroupIds(),
        devices: deviceIds(),
      }),
    });
  };

  const [installNotice, setInstallNotice] = createSignal<
    { tone: "success" | "warning"; text: string } | undefined
  >();

  const install = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.installApplication(params.tenantId, params.applicationId),
    onMutate: () => setInstallNotice(undefined),
    // Nothing queued is not a success: report why instead of showing a green
    // panel that looks like the install worked.
    onSuccess: (result) =>
      setInstallNotice(
        result.queued > 0
          ? {
              tone: "success",
              text:
                result.message ??
                `Queued ${result.queued} install command(s); skipped ${result.skipped}.`,
            }
          : {
              tone: "warning",
              text:
                result.message ??
                "No devices were eligible. Assign this application to a device or group first.",
            },
      ),
  }));

  const [confirmUninstall, setConfirmUninstall] = createSignal(false);

  const uninstall = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.uninstallApplication(params.tenantId, params.applicationId),
    onMutate: () => setInstallNotice(undefined),
    onSuccess: (result) => {
      setConfirmUninstall(false);
      setInstallNotice(
        result.queued > 0
          ? {
              tone: "success",
              text:
                result.message ??
                `Queued ${result.queued} uninstall command(s); the device timeline shows when the command result or a later inventory confirms removal.`,
            }
          : {
              tone: "warning",
              text:
                result.message ??
                "No device was eligible for removal. Mattrax only removes apps it installed.",
            },
      );
    },
  }));

  const saveStorefronts = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.patchApplicationStorefronts(params.tenantId, params.applicationId, {
        storefronts: storefronts().map((storefront) => {
          const storeId = storefront.storeId.trim();

          return {
            region: storefront.region.trim().toUpperCase(),
            storeId: storeId || null,
            available: Boolean(storeId),
          };
        }),
      }),
    onSuccess: async (result) => {
      setStorefrontNotice(
        result.availability === "unavailable"
          ? "Storefronts saved. No storefront carries this app, so it is marked unavailable."
          : "Storefront mapping saved.",
      );
      const refreshedAt = await invalidate();
      guard.markRefreshed(refreshedAt);
    },
  }));

  const refreshStorefronts = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.refreshApplicationStorefronts(params.tenantId, params.applicationId),
    onSuccess: async (result) => {
      const unlinked = result.unlinked
        ? ` ${result.unlinked.groups + result.unlinked.userGroups + result.unlinked.devices} assignment(s) were unlinked automatically.`
        : "";

      const errors =
        result.errors.length > 0
          ? ` ${result.errors.length} storefront(s) could not be checked.`
          : "";

      setStorefrontNotice(
        result.availability === "unavailable"
          ? `Checked ${result.storefronts.length} storefront(s); the app was not found in any of them.${unlinked}${errors}`
          : `Checked ${result.storefronts.length} storefront(s); the app is available.${errors}`,
      );
      const refreshedAt = await invalidate();
      guard.markRefreshed(refreshedAt);
    },
  }));

  const unlink = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.unlinkApplicationAssignments(params.tenantId, params.applicationId, {
        reason: "Application unavailable in the App Store",
      }),
    onSuccess: async (result) => {
      const total = result.removed.groups + result.removed.userGroups + result.removed.devices;

      setMessage(
        total === 0
          ? "There were no assignments to unlink."
          : `Unlinked ${total} assignment(s). The application and its install history were kept.`,
      );
      setConfirmUnlink(false);
      await invalidate();
    },
  }));

  const upload = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async () => {
      const file = await selectFile("*/*");

      return enterprise.uploadApplication(params.tenantId, params.applicationId, {
        fileName: file.name,
        contentType: file.type || undefined,
        content: arrayBufferToBase64(await file.arrayBuffer()),
      });
    },
    onSuccess: async (result) => {
      setMessage(`Uploaded ${result.fileName} (${result.size} bytes).`);
      await invalidate();
    },
  }));

  const uploadInstaller = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async (installerId: string) => {
      const file = await selectFile("*/*");

      return enterprise.uploadApplicationInstaller(
        params.tenantId,
        params.applicationId,
        installerId,
        {
          fileName: file.name,
          contentType: file.type || undefined,
          content: arrayBufferToBase64(await file.arrayBuffer()),
        },
      );
    },
    onSuccess: async (result) => {
      setMessage(`Uploaded ${result.fileName} (${result.size} bytes).`);
      await invalidate();
    },
  }));

  const [confirmDelete, setConfirmDelete] = createSignal(false);

  const remove = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteApplications(params.tenantId, [params.applicationId!]),
    onMutate: () =>
      optimisticallyRemoveCollectionItems(
        qc,
        enterpriseKeys.applications(params.tenantId),
        "applications",
        [params.applicationId!],
      ),
    onError: (_error, _variables, restore) => restore?.(),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: enterpriseKeys.applications(params.tenantId) });
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.entitySearchPrefix(params.tenantId, "application"),
      });
      navigate(`/t/${params.tenantId}/applications`);
    },
  }));

  const toggle = (set: () => Set<string>, update: (value: Set<string>) => void, id: string) => {
    const next = new Set(set());

    if (next.has(id)) next.delete(id);
    else next.add(id);
    update(next);
  };

  const updateStorefront = (index: number, patch: Partial<StorefrontDraft>) => {
    setStorefronts((current) =>
      current.map((storefront, itemIndex) =>
        itemIndex === index ? { ...storefront, ...patch } : storefront,
      ),
    );
  };

  const platform = () => row()?.platform;
  const canInstall = createMemo(() => installers().length > 0);
  const assignedCount = () => groupIds().size + userGroupIds().size + deviceIds().size;

  /** Why the install button is disabled, or undefined when it can be pressed. */
  const installDisabledReason = () => {
    if (row()?.availability === "unavailable")
      return "This application is unavailable in its App Store storefronts. Restore availability or unlink it first.";

    if (!canInstall()) return "Add at least one installer before installing.";

    if (assignedCount() === 0) return "Assign this application to a device or group first.";

    return undefined;
  };

  /** Why the uninstall button is disabled, or undefined when it can be pressed. */
  const uninstallDisabledReason = () => {
    if (platform() === "android" && assignedCount() > 0)
      return 'Android removes an app by taking it out of the Managed Google Play policy. Unassign it first, or turn on "Remove from devices when unassigned".';

    return undefined;
  };

  /** Prefer the installer column, then the first available storefront's id. */
  const storeId = () =>
    installers().find((installer) => installer.platform === "apple" && installer.storeId)
      ?.storeId ??
    row()?.storefronts.find((storefront) => storefront.available && storefront.storeId)?.storeId ??
    "";

  const licenceUsage = createMemo(() => compliance.data?.application ?? undefined);

  const vppAsset = createMemo(() =>
    (settledQueryData(vppAssets)?.assets ?? []).find((asset) => asset.adamId === storeId()),
  );

  const userAssignments = createMemo(() =>
    (settledQueryData(vppAssignments)?.userAssignments ?? []).filter(
      (assignment) => assignment.adamId === storeId(),
    ),
  );

  const assignableUsers = createMemo(() =>
    (settledQueryData(directory)?.users ?? []).filter((user) => !user.disabled),
  );

  const refreshVpp = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: enterpriseKeys.vpp(params.tenantId) }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.vppAssets(params.tenantId) }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.vppAssignments(params.tenantId) }),
    ]);
  };

  const assignVppUsers = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.assignVppUsers(params.tenantId, storeId(), {
        users: [...vppUserIds()],
      }),
    onSuccess: async (result) => {
      setVppUserIds(new Set<string>());
      setMessage(
        result.message ??
          `Assigned ${result.assigned} user licence(s)${result.pending ? `, ${result.pending} pending Apple confirmation` : ""}; queued ${result.queued} install(s).`,
      );
      await refreshVpp();
    },
  }));

  const releaseVppUser = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (userId: string) =>
      enterprise.releaseVppUsers(params.tenantId, storeId(), { users: [userId] }),
    onSuccess: async (result) => {
      setMessage(result.message ?? `Released ${result.released} user licence(s).`);
      await refreshVpp();
    },
  }));

  const reloadLatest = async () => {
    await app.refetch();
    guard.acceptLatest();
    setSeedEpoch((value) => value + 1);
  };

  return (
    <Page>
      <Show when={guard.conflict()}>
        <StaleWriteBanner
          reloading={app.isFetching}
          onReload={() => void reloadLatest()}
          onKeepMine={() => guard.acceptLatest()}
        />
      </Show>
      <PageHeader
        title={row()?.name ?? "Application"}
        description="Catalogue metadata, assignments and delivery."
        meta={
          <Show when={row()}>
            <PlatformBadge proto={row()!.platform} />
            <Badge variant="outline">{sourceLabel(row()!.source)}</Badge>
            <Show when={row()?.version}>
              <span class="font-mono text-xs text-muted-foreground">v{row()!.version}</span>
            </Show>
            <Show when={row()?.bundleId}>
              <span class="max-w-44 truncate font-mono text-xs text-muted-foreground">
                {row()!.bundleId}
              </span>
            </Show>
            <Show when={row()?.availability === "unavailable"}>
              <Badge variant="destructive" dot="destructive">
                Unavailable
              </Badge>
            </Show>
          </Show>
        }
        actions={
          <>
            <LinkButton href={`/t/${params.tenantId}/applications`} variant="outline">
              Back to applications
            </LinkButton>
            <Show when={writable()}>
              <Button
                variant="outline"
                disabled={
                  !canInstall() || install.isPending || installDisabledReason() !== undefined
                }
                title={installDisabledReason()}
                onClick={() => install.mutate()}
              >
                {installButtonLabel({
                  pending: install.isPending,
                  viaVpp: Boolean(vppAsset()),
                  platform: platform(),
                })}
              </Button>
              <Button
                variant="destructive"
                disabled={uninstall.isPending || uninstallDisabledReason() !== undefined}
                title={uninstallDisabledReason()}
                onClick={() => setConfirmUninstall(true)}
              >
                {uninstall.isPending ? "Uninstalling…" : "Uninstall from devices"}
              </Button>
            </Show>
          </>
        }
      />

      <Show
        when={row()}
        fallback={
          <Panel>
            <Show
              when={app.isError}
              fallback={
                <div class="space-y-2">
                  <div class="h-4 w-48 animate-pulse rounded bg-muted/60" />
                  <div class="h-28 animate-pulse rounded-lg bg-muted/40" />
                </div>
              }
            >
              <ErrorText error={app.error} />
            </Show>
          </Panel>
        }
      >
        {(application) => (
          <div class="grid gap-5 xl:grid-cols-4 xl:items-start">
            <div class="space-y-5 xl:col-span-3">
              <Show when={application().availability === "unavailable"}>
                <section
                  role="alert"
                  class="rounded-xl border border-warning/25 bg-warning/[0.07] p-3.5 text-warning-foreground"
                >
                  <div class="flex items-start gap-2.5">
                    <CircleAlert class="mt-0.5 size-4 shrink-0" />
                    <div class="min-w-0">
                      <h2 class="text-xs font-semibold text-warning-foreground">
                        Unavailable in the App Store
                      </h2>
                      <p class="mt-1 text-xs leading-relaxed text-warning-foreground">
                        {application().availabilityReason ??
                          "No configured App Store storefront currently lists this app."}
                        <Show when={application().lastSeenAt}>
                          {(lastSeen) => (
                            <>
                              {" Last seen "}
                              <TimeHoverCard
                                label="Last seen"
                                value={lastSeen()}
                                class="inline w-auto"
                              />
                              .
                            </>
                          )}
                        </Show>
                      </p>
                      <p class="mt-1 text-xs leading-relaxed text-warning-foreground/80">
                        New installs are not queued for assigned devices. Devices that already
                        installed the app keep their inventory; unlinking only removes the
                        assignments.
                      </p>
                      <Show when={writable()}>
                        <Button
                          variant="outline"
                          size="sm"
                          class="mt-2.5"
                          disabled={unlink.isPending}
                          onClick={() => setConfirmUnlink(true)}
                        >
                          {unlink.isPending ? "Unlinking…" : "Unlink from assignments"}
                        </Button>
                      </Show>
                    </div>
                  </div>
                </section>
              </Show>
              <Panel
                title="Details"
                description="Metadata, installer source and the upload attached to this app."
              >
                <div class="space-y-4">
                  <Show when={!writable()}>
                    <ReadOnlyNotice>
                      Your role can view this application but not change it.
                    </ReadOnlyNotice>
                  </Show>
                  <div class="flex flex-wrap items-center gap-2 text-xs">
                    <PlatformBadge proto={application().platform} />
                    <Badge variant="outline">{sourceLabel(application().source)}</Badge>
                    <Show when={application().sha256}>
                      {(sha) => (
                        <span class="truncate font-mono text-xs text-muted-foreground">
                          sha256 {sha().slice(0, 16)}…
                        </span>
                      )}
                    </Show>
                    <Show when={application().size}>
                      <span class="text-xs tabular-nums text-muted-foreground">
                        {formatBytes(application().size)}
                      </span>
                    </Show>
                  </div>

                  <QueryError error={vpp.error} onRetry={() => void vpp.refetch()} />
                  <QueryError error={vppAssets.error} onRetry={() => void vppAssets.refetch()} />

                  <Show when={vppAsset()}>
                    {(asset) => (
                      <div class="rounded-lg border border-border bg-surface p-3">
                        <div class="flex flex-wrap items-center gap-2">
                          <Badge variant="secondary">VPP</Badge>
                          <span class="text-xs font-medium text-foreground">{asset().name}</span>
                          <Show when={asset().bundleId}>
                            <span class="font-mono text-xs text-muted-foreground">
                              {asset().bundleId}
                            </span>
                          </Show>
                        </div>
                        <p class="mt-1 text-xs text-muted-foreground">
                          {asset().availableLicenses} of {asset().totalLicenses} licence
                          {asset().totalLicenses === 1 ? "" : "s"} available ·{" "}
                          {asset().assignedLicenses} assigned
                        </p>
                        <Show when={asset().availableLicenses === 0}>
                          <p class="mt-1 text-xs text-warning-foreground">
                            No licences are available. Installs will be skipped until a licence is
                            returned or purchased.
                          </p>
                        </Show>
                        <div class="mt-3 border-t border-border pt-3">
                          <div class="flex flex-wrap items-center justify-between gap-2">
                            <p class="text-xs font-medium text-foreground">User licences</p>
                            <span class="text-xs text-muted-foreground">
                              {
                                userAssignments().filter(
                                  (assignment) => assignment.state === "assigned",
                                ).length
                              }{" "}
                              assigned
                            </span>
                          </div>
                          <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                            A user licence follows the person's Apple Account. It is required for
                            personally owned (User Enrollment) devices and for books.
                          </p>
                          <Show when={userAssignments().length > 0}>
                            <ul class="mt-2 space-y-1">
                              <For each={userAssignments()}>
                                {(assignment) => (
                                  <li class="flex items-center justify-between gap-2 rounded-md border border-border/70 px-2 py-1.5">
                                    <div class="min-w-0">
                                      <p class="truncate text-xs font-medium text-foreground">
                                        {assignment.userName ?? assignment.userEmail}
                                      </p>
                                      <p class="truncate text-xs text-muted-foreground">
                                        {assignment.clientUserId} · {assignment.state}
                                      </p>
                                    </div>
                                    <Show
                                      when={
                                        writable() &&
                                        assignment.state === "assigned" &&
                                        asset().revocable
                                      }
                                    >
                                      <Button
                                        variant="ghost"
                                        size="sm"
                                        disabled={releaseVppUser.isPending}
                                        onClick={() => releaseVppUser.mutate(assignment.userId)}
                                      >
                                        Release
                                      </Button>
                                    </Show>
                                  </li>
                                )}
                              </For>
                            </ul>
                          </Show>
                          <Show when={writable()}>
                            <details class="mt-2">
                              <summary class="cursor-pointer text-xs font-medium text-foreground">
                                Assign to directory people
                              </summary>
                              <div class="mt-2 max-h-48 space-y-1 overflow-y-auto rounded-md border border-border p-2">
                                <For each={assignableUsers()}>
                                  {(user) => (
                                    <label class="flex items-center gap-2 text-xs text-foreground">
                                      <Checkbox
                                        checked={vppUserIds().has(user.id)}
                                        onCheckedChange={() =>
                                          toggle(vppUserIds, setVppUserIds, user.id)
                                        }
                                      />
                                      <span class="min-w-0 truncate">{user.name}</span>
                                      <span class="min-w-0 truncate text-muted-foreground">
                                        {user.email}
                                      </span>
                                    </label>
                                  )}
                                </For>
                              </div>
                              <Button
                                variant="outline"
                                size="sm"
                                class="mt-2"
                                disabled={
                                  assignVppUsers.isPending ||
                                  vppUserIds().size === 0 ||
                                  asset().availableLicenses === 0
                                }
                                onClick={() => assignVppUsers.mutate()}
                              >
                                {assignVppUsers.isPending ? "Assigning…" : "Assign user licences"}
                              </Button>
                              <ErrorText error={assignVppUsers.error ?? releaseVppUser.error} />
                            </details>
                          </Show>
                        </div>
                      </div>
                    )}
                  </Show>

                  <Show when={licenceUsage()}>
                    {(row) => (
                      <div class="rounded-lg border border-border bg-surface p-3">
                        <div class="flex flex-wrap items-center gap-2">
                          <Badge
                            variant={
                              row().licence?.status === "over-allocated" ? "warning" : "outline"
                            }
                          >
                            {row().licence ? "Licensed" : "No licence record"}
                          </Badge>
                          <span class="font-mono text-xs text-muted-foreground">
                            {row().applicationId}
                          </span>
                        </div>
                        <p class="mt-1 text-xs text-muted-foreground">
                          {row().installedDevices} installed · {row().usedLast30Days} used in 30
                          days · {row().usedLast90Days} used in 90 days
                          <Show when={!row().usageReported}>
                            {" "}
                            · usage is not reported on this platform
                          </Show>
                        </p>
                        <Show when={row().licence}>
                          {(licence) => (
                            <p class="mt-1 text-xs text-muted-foreground">
                              {licence().name} · {licence().seatsOwned} seats owned ·{" "}
                              {licence().status.replace("-", " ")}
                              <Show when={licence().renewalDue}> · renewal due</Show>
                            </p>
                          )}
                        </Show>
                        <p class="mt-1 text-xs text-muted-foreground">
                          <a
                            class="underline"
                            href={routes.tenant(params.tenantId).softwareLicences()}
                          >
                            Manage licence records
                          </a>
                        </p>
                      </div>
                    )}
                  </Show>

                  <Show
                    when={
                      platform() === "apple" &&
                      settledQueryData(vpp)?.configured &&
                      settledQueryData(vppAssets) &&
                      !vppAsset()
                    }
                  >
                    <p class="flex items-start gap-2 rounded-lg border border-warning/25 bg-warning/[0.07] p-3 text-xs leading-relaxed text-warning-foreground">
                      <CircleAlert class="mt-0.5 size-3.5 shrink-0" />
                      <span>
                        Apps and Books is configured, but no licence pool exists for this App Store
                        ID. Sync Apps and Books from Settings → Management before installing.
                      </span>
                    </p>
                  </Show>

                  <Field label="Name">
                    <Input
                      disabled={!writable()}
                      value={name()}
                      onInput={(e) => setName(e.currentTarget.value)}
                    />
                  </Field>
                  <div class="space-y-3">
                    <div class="flex items-center justify-between gap-2">
                      <p class="text-xs font-medium uppercase tracking-wide text-muted-foreground">
                        Installers
                      </p>
                      <Show when={writable()}>
                        <Button
                          variant="outline"
                          onClick={() =>
                            setInstallers((current) => [
                              ...current,
                              {
                                platform: "apple",
                                source: "manifest",
                                bundleId: bundleId(),
                                version: version(),
                                manifestUrl: "",
                                storeId: "",
                                minOsVersion: "",
                                requiredCapability: "",
                                windowsKind: "",
                                installCommand: "",
                                uninstallCommand: "",
                                installContext: "system",
                                detectionRules: "",
                                dependencies: "",
                                successReturnCodes: "0, 3010",
                                priority: "0",
                              },
                            ])
                          }
                        >
                          Add installer
                        </Button>
                      </Show>
                    </div>
                    <Show
                      when={installers().length > 0}
                      fallback={
                        <p class="text-xs text-muted-foreground">
                          This application has no installers.
                        </p>
                      }
                    >
                      <For each={installers()}>
                        {(installer, index) => (
                          <div class="space-y-3 rounded-lg border border-border bg-surface p-3">
                            <div class="flex items-center justify-between gap-2">
                              <span class="text-xs font-medium uppercase tracking-wide text-muted-foreground">
                                Installer {index() + 1}
                              </span>
                              <Show when={writable()}>
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  onClick={() =>
                                    setInstallers((current) =>
                                      current.filter((_, item) => item !== index()),
                                    )
                                  }
                                >
                                  Remove
                                </Button>
                              </Show>
                            </div>
                            <div class="grid gap-3 sm:grid-cols-2">
                              <Field label="Platform">
                                <NativeSelect
                                  disabled={!writable()}
                                  value={installer.platform}
                                  onChange={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? {
                                              ...item,
                                              // SAFETY: the <select> only offers the three
                                              platform: event.currentTarget
                                                .value as InstallerDraft["platform"],
                                            }
                                          : item,
                                      ),
                                    )
                                  }
                                >
                                  <option value="apple">Apple</option>
                                  <option value="win">Windows</option>
                                  <option value="android">Android</option>
                                </NativeSelect>
                              </Field>
                              <Field label="Source">
                                <NativeSelect
                                  disabled={!writable()}
                                  value={installer.source}
                                  onChange={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? {
                                              ...item,
                                              // SAFETY: the <select> only offers the three
                                              // InstallerDraft source values.
                                              source: event.currentTarget
                                                .value as InstallerDraft["source"],
                                            }
                                          : item,
                                      ),
                                    )
                                  }
                                >
                                  <option value="manifest">Manifest / native</option>
                                  <option value="store">Store</option>
                                  <option value="upload">Uploaded file</option>
                                </NativeSelect>
                              </Field>
                              <Field label={identityFieldLabel(installer.platform)}>
                                <Input
                                  disabled={!writable()}
                                  value={installer.bundleId}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? { ...item, bundleId: event.currentTarget.value }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Field label="Version">
                                <Input
                                  disabled={!writable()}
                                  value={installer.version}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? { ...item, version: event.currentTarget.value }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Field label="Manifest / installer URL">
                                <Input
                                  disabled={!writable()}
                                  value={installer.manifestUrl}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? { ...item, manifestUrl: event.currentTarget.value }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Field label="Store ID">
                                <Input
                                  disabled={!writable()}
                                  value={installer.storeId}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? { ...item, storeId: event.currentTarget.value }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Field label="Minimum OS" hint="Optional, e.g. 14.2">
                                <Input
                                  disabled={!writable()}
                                  value={installer.minOsVersion}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? { ...item, minOsVersion: event.currentTarget.value }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Field label="Required capability" hint="Optional, e.g. vpp">
                                <Input
                                  disabled={!writable()}
                                  value={installer.requiredCapability}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? {
                                              ...item,
                                              requiredCapability: event.currentTarget.value,
                                            }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Field label="Priority">
                                <Input
                                  type="number"
                                  disabled={!writable()}
                                  value={installer.priority}
                                  onInput={(event) =>
                                    setInstallers((current) =>
                                      current.map((item, itemIndex) =>
                                        itemIndex === index()
                                          ? { ...item, priority: event.currentTarget.value }
                                          : item,
                                      ),
                                    )
                                  }
                                />
                              </Field>
                              <Show when={installer.platform === "win"}>
                                <Field
                                  label="Windows package"
                                  hint="MSI, MSIX/AppX, Microsoft Store, or Win32"
                                >
                                  <NativeSelect
                                    disabled={!writable()}
                                    value={installer.windowsKind}
                                    onChange={(event) =>
                                      setInstallers((current) =>
                                        current.map((item, itemIndex) =>
                                          itemIndex === index()
                                            ? {
                                                ...item,
                                                windowsKind: event.currentTarget
                                                  .value as InstallerDraft["windowsKind"],
                                              }
                                            : item,
                                        ),
                                      )
                                    }
                                  >
                                    <option value="">Infer from source / file</option>
                                    <option value="msi">MSI (OMA-DM)</option>
                                    <option value="msix">MSIX (HostedInstall)</option>
                                    <option value="appx">AppX (HostedInstall)</option>
                                    <option value="store">Microsoft Store (StoreInstall)</option>
                                    <option value="win32">Win32 / .intunewin (mattraxd)</option>
                                  </NativeSelect>
                                </Field>
                                <Field
                                  label="Install context"
                                  hint="MSIX and Store can target a user; Win32 is SYSTEM only"
                                >
                                  <NativeSelect
                                    disabled={!writable()}
                                    value={installer.installContext}
                                    onChange={(event) =>
                                      setInstallers((current) =>
                                        current.map((item, itemIndex) =>
                                          itemIndex === index()
                                            ? {
                                                ...item,
                                                installContext: event.currentTarget
                                                  .value as InstallerDraft["installContext"],
                                              }
                                            : item,
                                        ),
                                      )
                                    }
                                  >
                                    <option value="system">Device (system)</option>
                                    <option
                                      value="user"
                                      disabled={installer.windowsKind === "win32"}
                                    >
                                      User (MSIX/Store only)
                                    </option>
                                  </NativeSelect>
                                </Field>
                                <Field
                                  label="Dependencies"
                                  hint="One HTTPS MSIX framework URL per line"
                                >
                                  <textarea
                                    class="min-h-16 w-full rounded-md border border-border bg-background px-2.5 py-2 font-mono text-xs"
                                    disabled={!writable()}
                                    value={installer.dependencies}
                                    onInput={(event) =>
                                      setInstallers((current) =>
                                        current.map((item, itemIndex) =>
                                          itemIndex === index()
                                            ? { ...item, dependencies: event.currentTarget.value }
                                            : item,
                                        ),
                                      )
                                    }
                                  />
                                </Field>
                                <Field
                                  label="Install command"
                                  hint="Win32 only; mattraxd downloads, SHA-256 verifies and runs it as SYSTEM"
                                >
                                  <Input
                                    disabled={!writable()}
                                    value={installer.installCommand}
                                    onInput={(event) =>
                                      setInstallers((current) =>
                                        current.map((item, itemIndex) =>
                                          itemIndex === index()
                                            ? { ...item, installCommand: event.currentTarget.value }
                                            : item,
                                        ),
                                      )
                                    }
                                  />
                                </Field>
                                <Field label="Uninstall command" hint="Win32 only">
                                  <Input
                                    disabled={!writable()}
                                    value={installer.uninstallCommand}
                                    onInput={(event) =>
                                      setInstallers((current) =>
                                        current.map((item, itemIndex) =>
                                          itemIndex === index()
                                            ? {
                                                ...item,
                                                uninstallCommand: event.currentTarget.value,
                                              }
                                            : item,
                                        ),
                                      )
                                    }
                                  />
                                </Field>
                                <Field
                                  label="Success exit codes"
                                  hint="Comma-separated; Win32 defaults to 0 and 3010"
                                >
                                  <Input
                                    disabled={!writable()}
                                    value={installer.successReturnCodes}
                                    onInput={(event) =>
                                      setInstallers((current) =>
                                        current.map((item, itemIndex) =>
                                          itemIndex === index()
                                            ? {
                                                ...item,
                                                successReturnCodes: event.currentTarget.value,
                                              }
                                            : item,
                                        ),
                                      )
                                    }
                                  />
                                </Field>
                                <div class="sm:col-span-2">
                                  <Field
                                    label="Detection rules"
                                    hint='One JSON object per line: {"type":"file","path":"C:\\Program Files\\App\\app.exe","version":"1.2"}, {"type":"registry","key":"HKLM\\Software\\Vendor","valueName":"Version","equals":"1.2"}, or {"type":"msi","productCode":"{GUID}"}'
                                  >
                                    <textarea
                                      class="min-h-20 w-full rounded-md border border-border bg-background px-2.5 py-2 font-mono text-xs"
                                      disabled={!writable()}
                                      value={installer.detectionRules}
                                      onInput={(event) =>
                                        setInstallers((current) =>
                                          current.map((item, itemIndex) =>
                                            itemIndex === index()
                                              ? {
                                                  ...item,
                                                  detectionRules: event.currentTarget.value,
                                                }
                                              : item,
                                          ),
                                        )
                                      }
                                    />
                                  </Field>
                                </div>
                                <Show when={installer.windowsKind === "win32"}>
                                  <p class="rounded-lg border border-border bg-muted/20 px-3 py-2 text-xs leading-relaxed text-muted-foreground sm:col-span-2">
                                    Win32 installs run as SYSTEM only; per-user installs are not
                                    supported. The assigned device must have the mattraxd agent
                                    provisioned with MATTRAX_SERVER_URL and MATTRAX_DEVICE_TOKEN;
                                    until its first poll Mattrax reports that nothing was queued.
                                    Mattrax does not unpack .intunewin packages, so upload the
                                    installer the command expects (or use a vendor .exe URL with its
                                    SHA-256). Detection rules support file, registry and MSI product
                                    code checks in this release.
                                  </p>
                                </Show>
                              </Show>
                            </div>
                            <Show when={installer.source === "upload"}>
                              <div class="flex flex-wrap items-center gap-2">
                                <Show when={writable()}>
                                  <Button
                                    variant="outline"
                                    disabled={!installer.id || uploadInstaller.isPending}
                                    onClick={() =>
                                      installer.id && uploadInstaller.mutate(installer.id)
                                    }
                                  >
                                    {uploadInstaller.isPending
                                      ? "Uploading…"
                                      : installer.id
                                        ? "Upload installer file"
                                        : "Save before uploading"}
                                  </Button>
                                </Show>
                                <span class="text-xs text-muted-foreground">
                                  {application().installers.find((item) => item.id === installer.id)
                                    ?.sha256
                                    ? `sha256 ${application()
                                        .installers.find((item) => item.id === installer.id)!
                                        .sha256!.slice(0, 16)}…`
                                    : "No file uploaded"}
                                </span>
                              </div>
                              <Show
                                when={
                                  application().installers.find((item) => item.id === installer.id)
                                    ?.provisioningExpiresAt
                                }
                              >
                                {(expiresAt) => (
                                  <p class="text-xs leading-relaxed text-muted-foreground">
                                    The embedded provisioning profile expires{" "}
                                    <TimeHoverCard
                                      label="Provisioning profile expires"
                                      value={expiresAt()}
                                      class="inline w-auto"
                                    />
                                    . Mattrax does not re-sign the upload; renew the enterprise or
                                    ad-hoc profile and upload the signed .ipa again before then.
                                  </p>
                                )}
                              </Show>
                            </Show>
                          </div>
                        )}
                      </For>
                    </Show>
                  </div>
                  <Field label="Notes">
                    <textarea
                      disabled={!writable()}
                      class={textareaClass}
                      value={notes()}
                      onInput={(e) => setNotes(e.currentTarget.value)}
                    />
                  </Field>
                  <Field
                    label="Self Service description"
                    hint="Shown to end users in the portal. Internal notes stay private."
                  >
                    <textarea
                      disabled={!writable()}
                      class={textareaClass}
                      value={selfServiceDescription()}
                      onInput={(e) => setSelfServiceDescription(e.currentTarget.value)}
                    />
                  </Field>
                  <label class="flex items-start gap-2.5 rounded-lg border border-border bg-surface p-3">
                    <Checkbox
                      class="mt-0.5 size-3.5"
                      checked={removeOnUnassign()}
                      disabled={!writable()}
                      onCheckedChange={(checked) => setRemoveOnUnassign(checked === true)}
                    />
                    <span class="min-w-0">
                      <span class="block text-xs font-medium text-foreground">
                        Remove from devices when unassigned
                      </span>
                      <span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
                        When this app's assignment is removed, Mattrax queues a removal on devices
                        where it recorded installing it. Apple devices also apply the rule at every
                        check-in, covering group membership changes. Packaged Windows apps and Win32
                        installs are reported removed when the agent's command result confirms it;
                        everything else waits for the next application inventory. Android removes
                        the package from the compiled Managed Google Play policy.
                      </span>
                    </span>
                  </label>
                  <div class="flex flex-wrap items-center gap-2 pt-1">
                    <Show when={writable()}>
                      <Button disabled={save.isPending} onClick={saveDraft}>
                        {save.isPending ? "Saving…" : "Save changes"}
                      </Button>
                      <Button
                        variant="outline"
                        disabled={upload.isPending}
                        onClick={() => upload.mutate()}
                      >
                        {upload.isPending ? "Uploading…" : "Upload file"}
                      </Button>
                    </Show>
                  </div>
                  <Show when={writable()}>
                    <div class="mt-3 border-t border-border pt-3">
                      <Button
                        variant="destructive"
                        disabled={remove.isPending}
                        onClick={() => setConfirmDelete(true)}
                      >
                        Delete application
                      </Button>
                    </div>
                  </Show>
                  <ErrorText
                    error={
                      save.error ??
                      upload.error ??
                      uploadInstaller.error ??
                      remove.error ??
                      unlink.error ??
                      install.error ??
                      uninstall.error
                    }
                  />
                  <Show when={message()}>
                    {(text) => (
                      <p
                        role="status"
                        class="animate-in rounded-lg border border-success/25 bg-success/[0.07] px-3 py-2 text-xs text-success-foreground motion-reduce:animate-none fade-in-0 duration-150 ease-swift"
                      >
                        {text()}
                      </p>
                    )}
                  </Show>
                  <Show when={installNotice()}>
                    {(notice) => (
                      <p
                        role="status"
                        class={
                          notice().tone === "success"
                            ? "animate-in rounded-lg border border-success/25 bg-success/[0.07] px-3 py-2 text-xs text-success-foreground motion-reduce:animate-none fade-in-0 duration-150 ease-swift"
                            : "animate-in rounded-lg border border-warning/25 bg-warning/[0.07] px-3 py-2 text-xs text-warning-foreground motion-reduce:animate-none fade-in-0 duration-150 ease-swift"
                        }
                      >
                        {notice().text}
                      </p>
                    )}
                  </Show>
                  <Show when={application().source === "upload"}>
                    <p class="rounded-lg border border-border bg-muted/20 px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                      {application().platform === "apple"
                        ? "Upload a signed .pkg for Macs or a signed .ipa for iPhone and iPad. Mattrax serves the file through a signed, expiring, device-bound URL: Macs install with InstallEnterpriseApplication and iOS/iPadOS install with InstallApplication against an OTA manifest Mattrax generates. The upload keeps its own provisioning profile; Mattrax does not re-sign it."
                        : "Uploaded files are kept for download; Windows installs from the MSI URL and Android installs from Managed Google Play."}
                    </p>
                  </Show>
                  <Show when={application().catalogueTitleId}>
                    <div class="flex flex-wrap items-center gap-2 rounded-lg border border-brand/25 bg-brand/[0.04] px-3 py-2 text-xs text-muted-foreground">
                      <Badge variant="secondary">Managed by catalogue</Badge>
                      <span class="font-mono">{application().catalogueTitleId}</span>
                      <Show when={application().catalogueTargetVersion}>
                        {" "}
                        · target {application().catalogueTargetVersion}
                      </Show>
                    </div>
                  </Show>
                </div>
              </Panel>

              <Show when={(application().catalogueDevices ?? []).length > 0}>
                <Panel
                  title="Catalogue devices"
                  description="Installed version against the current catalogue target. A behind device is still on an older release."
                  actions={
                    <Badge variant="secondary">
                      {application().catalogueSummary?.behind ?? 0} behind
                    </Badge>
                  }
                  flush
                >
                  <ul class="max-h-96 divide-y divide-border overflow-auto">
                    <For each={application().catalogueDevices}>
                      {(state) => (
                        <li class="space-y-1 px-4 py-2.5 text-xs">
                          <div class="flex flex-wrap items-center justify-between gap-2">
                            <a
                              class="min-w-0 flex-1 truncate font-medium text-foreground hover:underline"
                              href={routes.tenant(params.tenantId).device(state.deviceId)}
                            >
                              {state.deviceName}
                            </a>
                            <Badge variant={state.state === "current" ? "outline" : "secondary"}>
                              {state.state === "current"
                                ? "Current"
                                : state.state === "behind"
                                  ? "Behind"
                                  : state.state === "updating"
                                    ? "Updating"
                                    : state.state === "failed"
                                      ? "Failed"
                                      : "Unknown"}
                            </Badge>
                          </div>
                          <p class="text-muted-foreground">
                            {state.installedVersion ?? "Not reported"}
                            {" → "}
                            {state.targetVersion ?? "No target"}
                          </p>
                          <Show when={state.lastAttemptAt}>
                            <p class="text-muted-foreground">
                              Last attempt{" "}
                              <TimeHoverCard
                                label="Last attempt"
                                value={state.lastAttemptAt}
                                class="inline w-auto"
                              />
                              <Show when={state.lastAttemptReason}>
                                {" · "}
                                {state.lastAttemptReason}
                              </Show>
                            </p>
                          </Show>
                        </li>
                      )}
                    </For>
                  </ul>
                </Panel>
              </Show>
            </div>

            <div class="space-y-5">
              <Panel
                title="Assignments"
                description="Saved with the form above."
                actions={<Badge variant="secondary">{assignedCount()}</Badge>}
              >
                <div class="space-y-4">
                  <div>
                    <p class="mb-1.5 flex items-center justify-between gap-2 text-xs font-medium uppercase tracking-wide text-muted-foreground">
                      <span>Groups</span>
                      <span class="tabular-nums">{groupIds().size}</span>
                    </p>
                    <Show
                      when={writable()}
                      fallback={
                        <PickerSelectionSummary
                          options={optimisticGroups().map((group) => ({
                            id: group.id,
                            name: group.name,
                          }))}
                          empty="No groups assigned."
                        />
                      }
                    >
                      <Show
                        when={groupPickerOpen()}
                        fallback={
                          <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                            <p class="text-xs text-muted-foreground">
                              Load the group list to change group assignments.
                            </p>
                            <Button
                              size="xs"
                              variant="outline"
                              disabled={!writable()}
                              onClick={() => setGroupPickerOpen(true)}
                            >
                              Load groups
                            </Button>
                          </div>
                        }
                      >
                        <PagedPicker
                          options={groupPickerOptions()}
                          total={groups.data?.pages.at(-1)?.total}
                          search={groupSearch()}
                          onSearch={setGroupSearch}
                          label="Search groups"
                          placeholder="Search groups…"
                          loading={groups.isPending}
                          fetching={groups.isFetching}
                          error={groupOptions().length === 0 ? groups.error : undefined}
                          onRetry={() => void groups.refetch()}
                          hasMore={groups.hasNextPage}
                          loadingMore={groups.isFetchingNextPage}
                          loadMoreError={groups.isFetchNextPageError}
                          onLoadMore={() => {
                            if (groups.hasNextPage && !groups.isFetchingNextPage)
                              void groups.fetchNextPage().catch(() => {});
                          }}
                          viewportHeight={192}
                          rowHeight={32}
                          empty={
                            <p class="px-2.5 py-3 text-xs text-muted-foreground">
                              No groups match that search.
                            </p>
                          }
                          emptyIdle={
                            <p class="px-2.5 py-3 text-xs text-muted-foreground">No groups yet.</p>
                          }
                        >
                          {(option) => (
                            <label class="flex items-center gap-2 px-2.5 text-xs transition-colors duration-150 ease-swift hover:bg-muted/30">
                              <Checkbox
                                class="size-3.5"
                                checked={groupIds().has(option.id)}
                                disabled={!writable()}
                                onCheckedChange={() => toggle(groupIds, setGroupIds, option.id)}
                              />
                              <span class="min-w-0 truncate">{option.name}</span>
                            </label>
                          )}
                        </PagedPicker>
                      </Show>
                    </Show>
                  </div>
                  <div>
                    <p class="mb-1.5 flex items-center justify-between gap-2 text-xs font-medium uppercase tracking-wide text-muted-foreground">
                      <span>Directory groups</span>
                      <span class="tabular-nums">{userGroupIds().size}</span>
                    </p>
                    <Show
                      when={writable()}
                      fallback={
                        <PickerSelectionSummary
                          options={optimisticUserGroups().map((group) => ({
                            id: group.id,
                            name: group.name,
                          }))}
                          empty="No directory groups assigned."
                        />
                      }
                    >
                      <Show
                        when={userGroupPickerOpen()}
                        fallback={
                          <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                            <p class="text-xs text-muted-foreground">
                              Load the directory to change directory-group assignments.
                            </p>
                            <Button
                              size="xs"
                              variant="outline"
                              disabled={!writable()}
                              onClick={() => setUserGroupPickerOpen(true)}
                            >
                              Load directory groups
                            </Button>
                          </div>
                        }
                      >
                        <PagedPicker
                          options={userGroupPickerOptions()}
                          total={userGroups.data?.pages.at(-1)?.total}
                          search={userGroupSearch()}
                          onSearch={setUserGroupSearch}
                          label="Search directory groups"
                          placeholder="Search directory groups…"
                          loading={userGroups.isPending}
                          fetching={userGroups.isFetching}
                          error={userGroupOptions().length === 0 ? userGroups.error : undefined}
                          onRetry={() => void userGroups.refetch()}
                          hasMore={userGroups.hasNextPage}
                          loadingMore={userGroups.isFetchingNextPage}
                          loadMoreError={userGroups.isFetchNextPageError}
                          onLoadMore={() => {
                            if (userGroups.hasNextPage && !userGroups.isFetchingNextPage)
                              void userGroups.fetchNextPage().catch(() => {});
                          }}
                          viewportHeight={192}
                          rowHeight={32}
                          empty={
                            <p class="px-2.5 py-3 text-xs text-muted-foreground">
                              No directory groups match that search.
                            </p>
                          }
                          emptyIdle={
                            <p class="px-2.5 py-3 text-xs text-muted-foreground">
                              No directory groups synced yet.
                            </p>
                          }
                        >
                          {(option) => (
                            <label class="flex items-center gap-2 px-2.5 text-xs transition-colors duration-150 ease-swift hover:bg-muted/30">
                              <Checkbox
                                class="size-3.5"
                                checked={userGroupIds().has(option.id)}
                                disabled={!writable()}
                                onCheckedChange={() =>
                                  toggle(userGroupIds, setUserGroupIds, option.id)
                                }
                              />
                              <span class="min-w-0 flex-1 truncate">{option.name}</span>
                              <span class="shrink-0 text-xs tabular-nums text-muted-foreground">
                                {option.detail}
                              </span>
                            </label>
                          )}
                        </PagedPicker>
                      </Show>
                    </Show>
                    <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                      Members' linked devices receive the application. Directory group membership
                      follows the IdP.
                    </p>
                  </div>
                  <div>
                    <p class="mb-1.5 flex items-center justify-between gap-2 text-xs font-medium uppercase tracking-wide text-muted-foreground">
                      <span>Devices</span>
                      <span class="tabular-nums">{deviceIds().size}</span>
                    </p>
                    <Show
                      when={writable()}
                      fallback={
                        <PickerSelectionSummary
                          options={optimisticDevices().map((device) => ({
                            id: device.id,
                            name: device.name,
                          }))}
                          empty="No devices assigned."
                        />
                      }
                    >
                      <Show
                        when={devicePickerOpen()}
                        fallback={
                          <div class="flex items-center justify-between gap-3 rounded-lg border border-dashed border-border px-3 py-2.5">
                            <p class="text-xs text-muted-foreground">
                              Load the device list to change direct assignments.
                            </p>
                            <Button
                              size="xs"
                              variant="outline"
                              disabled={!writable()}
                              onClick={() => setDevicePickerOpen(true)}
                            >
                              Load devices
                            </Button>
                          </div>
                        }
                      >
                        <PagedPicker
                          options={devicePickerOptions()}
                          total={devices.data?.pages.at(-1)?.total}
                          search={deviceSearch()}
                          onSearch={setDeviceSearch}
                          label="Search devices"
                          placeholder="Search devices…"
                          loading={devices.isPending}
                          fetching={devices.isFetching}
                          error={deviceOptions().length === 0 ? devices.error : undefined}
                          onRetry={() => void devices.refetch()}
                          hasMore={devices.hasNextPage}
                          loadingMore={devices.isFetchingNextPage}
                          loadMoreError={devices.isFetchNextPageError}
                          onLoadMore={() => {
                            if (devices.hasNextPage && !devices.isFetchingNextPage)
                              void devices.fetchNextPage().catch(() => {});
                          }}
                          viewportHeight={192}
                          rowHeight={32}
                          empty={
                            <p class="px-2.5 py-3 text-xs text-muted-foreground">
                              No devices match that search.
                            </p>
                          }
                          emptyIdle={
                            <p class="px-2.5 py-3 text-xs text-muted-foreground">
                              No devices enrolled yet.
                            </p>
                          }
                        >
                          {(option) => (
                            <label class="flex items-center gap-2 px-2.5 text-xs transition-colors duration-150 ease-swift hover:bg-muted/30">
                              <Checkbox
                                class="size-3.5"
                                checked={deviceIds().has(option.id)}
                                disabled={!writable()}
                                onCheckedChange={() => toggle(deviceIds, setDeviceIds, option.id)}
                              />
                              <span class="min-w-0 flex-1 truncate">{option.name}</span>
                              <span class="shrink-0 text-xs uppercase tracking-wide text-muted-foreground">
                                {option.badge}
                              </span>
                            </label>
                          )}
                        </PagedPicker>
                      </Show>
                    </Show>
                  </div>
                  <p class="text-xs leading-relaxed text-muted-foreground">
                    Assignments are saved with the form. Apple installs are queued on the next
                    check-in; Windows runs the MSI on its next SyncML check-in; Android repushes the
                    Managed Google Play policy.
                  </p>
                </div>
              </Panel>

              <Panel title="Delivery" description="Where this installer resolves from.">
                <dl class="space-y-2 text-xs">
                  <div class="flex items-center justify-between gap-3">
                    <dt class="text-muted-foreground">Resolved devices</dt>
                    <dd class="tabular-nums text-foreground">
                      {application().resolvedDevicesCount ?? 0}
                    </dd>
                  </div>
                  <div class="flex items-center justify-between gap-3">
                    <dt class="text-muted-foreground">Platform</dt>
                    <dd>
                      <PlatformBadge proto={application().platform} />
                    </dd>
                  </div>
                  <div class="flex items-center justify-between gap-3">
                    <dt class="text-muted-foreground">Source</dt>
                    <dd class="text-foreground">{sourceLabel(application().source)}</dd>
                  </div>
                  <Show when={application().manifestUrl}>
                    <div class="min-w-0">
                      <dt class="text-muted-foreground">Manifest</dt>
                      <dd class="truncate font-mono text-xs text-foreground">
                        {application().manifestUrl}
                      </dd>
                    </div>
                  </Show>
                  <Show when={application().storeId}>
                    <div class="flex items-center justify-between gap-3">
                      <dt class="text-muted-foreground">Store ID</dt>
                      <dd class="font-mono text-xs text-foreground">{application().storeId}</dd>
                    </div>
                  </Show>
                  <div class="flex items-center justify-between gap-3">
                    <dt class="text-muted-foreground">Install</dt>
                    <dd class="text-xs text-foreground">
                      {installMechanismLabel(application().platform)}
                    </dd>
                  </div>
                </dl>
              </Panel>

              <Show when={application().platform === "apple" || storefronts().length > 0}>
                <Panel
                  title="App Store regions"
                  description="Storefront-specific ids and availability. The tenant's default region is preferred when resolving an id for a device."
                  actions={<Badge variant="secondary">{storefronts().length}</Badge>}
                >
                  <div class="space-y-3">
                    <Show
                      when={storefronts().length > 0}
                      fallback={
                        <p class="rounded-lg border border-border bg-surface px-3 py-2.5 text-xs leading-relaxed text-muted-foreground">
                          No storefronts recorded. Refresh availability to check the tenant's
                          default storefront, or add a region with its App Store ID.
                        </p>
                      }
                    >
                      <For each={storefronts()}>
                        {(draft, index) => {
                          const server = () =>
                            application().storefronts.find(
                              (storefront) =>
                                storefront.region === draft.region.trim().toUpperCase(),
                            );

                          return (
                            <div class="space-y-2 rounded-lg border border-border bg-surface p-2.5">
                              <div class="flex flex-wrap items-center justify-between gap-2">
                                <div class="flex flex-wrap items-center gap-1.5">
                                  <Show
                                    when={server()}
                                    fallback={<Badge variant="outline">Not checked</Badge>}
                                  >
                                    {(storefront) => (
                                      <Badge
                                        variant={storefront().available ? "success" : "destructive"}
                                        dot={storefront().available ? "success" : "destructive"}
                                      >
                                        {storefront().available ? "Available" : "Unavailable"}
                                      </Badge>
                                    )}
                                  </Show>
                                  <Show when={server()}>
                                    {(storefront) => (
                                      <span class="font-mono text-xs text-muted-foreground">
                                        {storefront().source === "lookup"
                                          ? "Apple lookup"
                                          : "Manual"}
                                      </span>
                                    )}
                                  </Show>
                                </div>
                                <Show when={writable()}>
                                  <Button
                                    variant="ghost"
                                    size="sm"
                                    onClick={() =>
                                      setStorefronts((current) =>
                                        current.filter((_, itemIndex) => itemIndex !== index()),
                                      )
                                    }
                                  >
                                    Remove
                                  </Button>
                                </Show>
                              </div>
                              <div class="grid gap-2 sm:grid-cols-2">
                                <Field label="Region">
                                  <Input
                                    disabled={!writable()}
                                    maxlength={2}
                                    value={draft.region}
                                    placeholder="US"
                                    onInput={(event) =>
                                      updateStorefront(index(), {
                                        region: event.currentTarget.value
                                          .replaceAll(/[^a-zA-Z]/g, "")
                                          .toUpperCase(),
                                      })
                                    }
                                  />
                                </Field>
                                <Field label="App Store ID">
                                  <Input
                                    disabled={!writable()}
                                    value={draft.storeId}
                                    placeholder="361309726"
                                    onInput={(event) =>
                                      updateStorefront(index(), {
                                        storeId: event.currentTarget.value,
                                      })
                                    }
                                  />
                                </Field>
                              </div>
                              <Show when={server()}>
                                {(storefront) => (
                                  <p class="text-xs leading-relaxed text-muted-foreground">
                                    <Show
                                      when={storefront().lastSeenAt}
                                      fallback={<>Not seen in this storefront yet.</>}
                                    >
                                      {(lastSeen) => (
                                        <>
                                          Last seen{" "}
                                          <TimeHoverCard
                                            label="Last seen"
                                            value={lastSeen()}
                                            class="inline w-auto"
                                          />
                                          .{" "}
                                        </>
                                      )}
                                    </Show>
                                    Checked{" "}
                                    <TimeHoverCard
                                      label="Storefront checked"
                                      value={storefront().checkedAt}
                                      class="inline w-auto"
                                    />
                                    .
                                    <Show when={storefront().reason}>
                                      {(reason) => <> {reason()}</>}
                                    </Show>
                                  </p>
                                )}
                              </Show>
                            </div>
                          );
                        }}
                      </For>
                    </Show>

                    <Show when={writable()}>
                      <div class="flex flex-wrap items-center gap-2">
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() =>
                            setStorefronts((current) => [...current, { region: "", storeId: "" }])
                          }
                        >
                          Add region
                        </Button>
                        <Button
                          size="sm"
                          disabled={saveStorefronts.isPending}
                          onClick={() => saveStorefronts.mutate()}
                        >
                          {saveStorefronts.isPending ? "Saving…" : "Save regions"}
                        </Button>
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={refreshStorefronts.isPending}
                          onClick={() => refreshStorefronts.mutate()}
                        >
                          {refreshStorefronts.isPending ? "Checking…" : "Refresh availability"}
                        </Button>
                      </div>
                    </Show>

                    <Show when={storefrontNotice()}>
                      {(notice) => (
                        <p
                          role="status"
                          class="rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground"
                        >
                          {notice()}
                        </p>
                      )}
                    </Show>
                    <ErrorText error={saveStorefronts.error ?? refreshStorefronts.error} />
                  </div>
                </Panel>
              </Show>
            </div>
          </div>
        )}
      </Show>

      <ConfirmDialog
        open={confirmDelete()}
        onOpenChange={setConfirmDelete}
        title={`Delete ${row()?.name ?? "this application"}?`}
        description="This removes the application and its assignments. This cannot be undone."
        confirmLabel="Delete application"
        destructive
        pending={remove.isPending}
        onConfirm={() => remove.mutate()}
      />

      <ConfirmDialog
        open={confirmUnlink()}
        onOpenChange={setConfirmUnlink}
        title={`Unlink ${row()?.name ?? "this application"} from its assignments?`}
        description="Group, directory-group and direct-device assignments are removed. The application record and every device's install history are kept, so you can relink it later."
        confirmLabel="Unlink assignments"
        pending={unlink.isPending}
        onConfirm={() => unlink.mutate()}
      />

      <ConfirmDialog
        open={confirmUninstall()}
        onOpenChange={setConfirmUninstall}
        title={`Remove ${row()?.name ?? "this application"} from its devices?`}
        description="Mattrax queues a removal only on devices where it recorded installing the app. The app stays assigned, so the next install or check-in can put it back. Managed app data may be removed with the app; no platform here offers a separate keep-data switch."
        confirmLabel="Queue uninstall"
        destructive
        pending={uninstall.isPending}
        onConfirm={() => uninstall.mutate()}
      />
    </Page>
  );
}
