import { GroupId } from "@mattrax/crypto";
import { useInfiniteQuery, useMutation, useQuery } from "@tanstack/solid-query";
import { Match, Option, Schema } from "effect";
import { optimisticallyPatchItem, optimisticallyRemoveDevices } from "~/lib/optimistic";
import { defaultApplyNameToDevice, shouldQueueDeviceNamePush } from "~/lib/device-name";
import type { QueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createOptimistic, createSignal } from "solid-js";
import {
  APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH,
  DeviceLockScreenDelivery,
} from "@mattrax/enterprise-domain/client";
import type {
  AppleUserActionName,
  DeviceActionName,
  DeviceRow,
} from "@mattrax/enterprise-domain/client";
import type { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { mergeActivityPages } from "~/lib/device-activity";
import { policyDeliveryLabel, policyDeliveryState } from "~/lib/device-scope";
import { deliveryTone as deliveryToneOf } from "./health";
import { deviceRestrictedSoftwareQueryEnabled } from "~/lib/restricted-software-query";
import { copyToClipboard, toast } from "~/components/toast";
import { EffectivePolicyResponse } from "@mattrax/enterprise-domain/client";
import type { DeviceCommandPayload } from "./command-payload";
import type { LostModeState } from "./lost-mode";
import { settledQueryData } from "~/lib/settled-query-data";
import {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";

const decodeEffectivePolicy = Schema.decodeUnknownOption(EffectivePolicyResponse);
import type { GroupMembership, GroupMembershipState } from "./device-detail-ui";

/** The command endpoint returns the newest 200 rows; page them on the client. */
export const COMMAND_FETCH_LIMIT = 200;

export const COMMAND_PAGE_SIZE = 20;

export const ACTIVITY_PAGE_SIZE = 50;

export type DeviceControllerScope = {
  readonly tenantId: string | undefined;
  readonly deviceId: string | undefined;
  readonly queryClient: QueryClient;
  readonly enterprise: typeof enterprise;
  readonly enterpriseQueries: typeof enterpriseQueries;
  readonly toast: typeof toast;
};

/** Users and the Apple user channels that receive user-scoped policy. */
export function useDeviceUsers(scope: DeviceControllerScope) {
  const deviceUsers = useQuery(() =>
    scope.enterpriseQueries.deviceUsers(scope.tenantId, scope.deviceId),
  );

  const [userSearch, setUserSearch] = createSignal("");
  const userTerm = createDebouncedSignal(userSearch);
  const directory = useInfiniteQuery(() => ({
    ...scope.enterpriseQueries.searchUsers(scope.tenantId, {
      q: userTerm(),
      limit: 50,
    }),
    enabled: Boolean(scope.tenantId),
  }));
  const [selectedUsers, setSelectedUsers] = createSignal<Set<string>>(new Set());
  const [usersMessage, setUsersMessage] = createSignal<string | null>(null);
  const [usersDirty, setUsersDirty] = createSignal(false);

  const userOptions = createMemo(() =>
    (directory.isSuccess ? directory.data.pages : []).flatMap((page) =>
      page.users.map((user) => ({
        id: user.id,
        name: user.name,
        detail: user.email,
        badge: user.source,
      })),
    ),
  );
  const userIndex = createPickerOptionIndex();
  createEffect(
    () => userOptions(),
    (options) => {
      userIndex.remember(options);
    },
  );
  createEffect(
    () => settledQueryData(deviceUsers)?.users,
    (users) => {
      if (!users) return;
      userIndex.remember(
        users.map((user) => ({ id: user.id, name: user.name, detail: user.email })),
      );
    },
  );

  const directoryUsers = createMemo(() =>
    mergePickerOptions(userOptions(), selectedUsers(), userIndex.known()),
  );
  const directoryTotal = () => directory.data?.pages.at(-1)?.total;
  const loadMoreUsers = () => {
    if (directory.hasNextPage && !directory.isFetchingNextPage)
      void directory.fetchNextPage().catch(() => {});
  };

  createEffect(
    () => settledQueryData(deviceUsers),
    (data) => {
      // A background refetch must not discard unsaved checkbox changes.
      if (!data || usersDirty()) return;
      setSelectedUsers(new Set(data.users.map((user) => user.id)));
    },
  );

  const toggleUser = (id: string) => {
    const next = new Set(selectedUsers());

    if (next.has(id)) next.delete(id);
    else next.add(id);
    setSelectedUsers(next);
    setUsersDirty(true);
  };

  const saveUsers = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      scope.enterprise.setDeviceUsers(scope.tenantId, scope.deviceId, [...selectedUsers()]),
    onSuccess: async () => {
      setUsersMessage("Device users saved.");
      setUsersDirty(false);
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceUsers(scope.tenantId, scope.deviceId),
      });
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceEffectivePolicy(scope.tenantId, scope.deviceId),
      });
    },
  }));

  const reset = () => {
    setSelectedUsers(new Set<string>());
    setUsersDirty(false);
    setUsersMessage(null);
  };

  return {
    deviceUsers,
    directory,
    directoryUsers,
    directoryTotal,
    userSearch,
    setUserSearch,
    loadMoreUsers,
    selectedUsers,
    usersMessage,
    usersDirty,
    toggleUser,
    saveUsers,
    reset,
  };
}

/** Apple's per-user channels, including the directory binding actions. */
export function useAppleUserChannels(scope: DeviceControllerScope) {
  const appleUsers = useQuery(() =>
    scope.enterpriseQueries.deviceAppleUsers(scope.tenantId, scope.deviceId),
  );

  const [appleUserMessage, setAppleUserMessage] = createSignal<string | null>(null);

  const appleUserAction = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (input: { userId: string; action: AppleUserActionName }) =>
      scope.enterprise.deviceAppleUserAction(
        scope.tenantId,
        scope.deviceId,
        input.userId,
        input.action,
      ),
    onSuccess: async (_result, input) => {
      setAppleUserMessage(
        input.action === "sync"
          ? "Wake-up sent to the user channel."
          : "Profile refresh queued for the user channel.",
      );
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceAppleUsers(scope.tenantId, scope.deviceId),
      });
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.item(scope.tenantId, "device", scope.deviceId),
      });
    },
  }));

  const bindAppleIdentity = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (input: { platformUserId: string; userId: string }) =>
      scope.enterprise.bindAppleUserIdentity(
        scope.tenantId,
        scope.deviceId,
        input.platformUserId,
        input.userId,
      ),
    onSuccess: async () => {
      setAppleUserMessage("Directory identity linked. The user channel will sync its policy.");
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceAppleUsers(scope.tenantId, scope.deviceId),
      });
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceEffectivePolicy(scope.tenantId, scope.deviceId),
      });
    },
  }));

  const unbindAppleIdentity = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (platformUserId: string) =>
      scope.enterprise.unbindAppleUserIdentity(scope.tenantId, scope.deviceId, platformUserId),
    onSuccess: async () => {
      setAppleUserMessage(
        "Directory identity removed. This channel no longer receives user policy.",
      );
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceAppleUsers(scope.tenantId, scope.deviceId),
      });
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceEffectivePolicy(scope.tenantId, scope.deviceId),
      });
    },
  }));

  const reset = () => setAppleUserMessage(null);

  return {
    appleUsers,
    appleUserMessage,
    appleUserAction,
    bindAppleIdentity,
    unbindAppleIdentity,
    reset,
  };
}

/** Command history and the infinite activity feed. */
export function useDeviceActivity(scope: DeviceControllerScope) {
  const commands = useQuery(() =>
    scope.enterpriseQueries.deviceCommands(scope.tenantId, scope.deviceId),
  );

  // Infinite queries are client-driven; the first page during SSR would not
  // carry the request cookie and would render as unauthenticated.
  const activity = useInfiniteQuery(() =>
    scope.enterpriseQueries.deviceActivity(scope.tenantId, scope.deviceId, ACTIVITY_PAGE_SIZE),
  );

  const activityEvents = createMemo(() => mergeActivityPages(settledQueryData(activity)?.pages));

  // Command history pages on the client: the endpoint already bounds the
  // response, and this keeps the panel's height predictable.
  const [commandLimit, setCommandLimit] = createSignal(COMMAND_PAGE_SIZE);

  const commandRows = () => settledQueryData(commands)?.commands ?? [];
  const visibleCommands = () => commandRows().slice(0, commandLimit());
  const hasOlderCommands = () => commandRows().length > commandLimit();
  const commandHistoryTruncated = () => commandRows().length >= COMMAND_FETCH_LIMIT;

  const reset = () => setCommandLimit(COMMAND_PAGE_SIZE);

  return {
    commands,
    activity,
    activityEvents,
    setCommandLimit,
    commandRows,
    visibleCommands,
    hasOlderCommands,
    commandHistoryTruncated,
    reset,
  };
}

export function useDeviceHealth(scope: DeviceControllerScope, proto: () => string | undefined) {
  const health = useQuery(() =>
    scope.enterpriseQueries.deviceHealth(scope.tenantId, scope.deviceId),
  );

  const deliveryBadge = (policy: { policyId: string; kinds: ReadonlyArray<string> }) => {
    if (proto() === "apple" && health.isPending)
      return { label: "Checking…", tone: "muted" as const };

    if (proto() === "apple" && health.isError) return { label: "Unknown", tone: "muted" as const };

    const state = policyDeliveryState({
      policyId: policy.policyId,
      kinds: policy.kinds,
      declarations: settledQueryData(health)?.declarations,
      tracked: proto() === "apple",
    });

    return { label: policyDeliveryLabel(state), tone: deliveryToneOf(state) };
  };

  return { health, deliveryBadge };
}

/** Device applications and the restricted-software view. */
export function useDeviceApplications(
  scope: DeviceControllerScope,
  options: {
    readonly canReadRestricted: () => boolean;
    readonly canReadPatch: () => boolean;
    readonly overview: () => boolean;
  },
) {
  const applications = useQuery(() =>
    scope.enterpriseQueries.deviceApplications(scope.tenantId, scope.deviceId),
  );

  const restrictedSoftware = useQuery(() => {
    const optionsForQuery = scope.enterpriseQueries.deviceRestrictedSoftware(
      scope.tenantId,
      scope.deviceId,
    );

    return {
      ...optionsForQuery,
      enabled:
        optionsForQuery.enabled &&
        deviceRestrictedSoftwareQueryEnabled({
          canRead: options.canReadRestricted(),
          overview: options.overview(),
          hasDevice: Boolean(scope.tenantId && scope.deviceId),
        }),
    };
  });

  const patchStatus = useQuery(() => {
    const optionsForQuery = scope.enterpriseQueries.devicePatchStatus(
      scope.tenantId,
      scope.deviceId,
    );

    return {
      ...optionsForQuery,
      enabled:
        optionsForQuery.enabled &&
        options.canReadPatch() &&
        Boolean(scope.tenantId && scope.deviceId),
    };
  });

  const appNames = () => settledQueryData(applications)?.applications ?? [];
  const catalogue = () => settledQueryData(applications)?.catalogue ?? [];

  return { applications, restrictedSoftware, patchStatus, appNames, catalogue };
}

/** The generic device command mutation plus the transient lock PIN result. */
export function useDeviceRemoteActions(
  scope: DeviceControllerScope,
  invalidate: () => Promise<void>,
) {
  const [lockPin, setLockPin] = createSignal<string | null>(null);
  const [manifestUrl, setManifestUrl] = createSignal("");
  const [osUpdateAction, setOsUpdateAction] = createSignal<
    "InstallASAP" | "InstallLater" | "NotifyOnly"
  >("InstallASAP");
  const [osUpdateDeadline, setOsUpdateDeadline] = createSignal("");

  let lastCommandAction: NonNullable<DeviceCommandPayload>["action"] | undefined;

  const command = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (payload?: DeviceCommandPayload) => {
      const value = payload ?? { action: "sync" as const };

      lastCommandAction = value.action;

      return scope.enterprise.deviceAction(scope.tenantId, scope.deviceId, value);
    },
    onSuccess: async (result) => {
      setLockPin(result.pin ?? null);

      if (lastCommandAction === "selective-wipe")
        scope.toast.success("Selective wipe requested", {
          description:
            "Only organisation data is removed. The device leaves management and must be enrolled again to use work apps.",
        });

      if (result.returnToService) {
        const summary = result.returnToService;

        scope.toast.success("Return to Service requested", {
          description: summary.automatedDeviceEnrollment
            ? "The device will erase, rejoin Wi-Fi and re-enroll through Automated Device Enrollment."
            : "The device will erase, rejoin Wi-Fi and re-enroll using its embedded enrolment profile.",
        });
      }

      if (result.freshStart) {
        scope.toast[result.freshStart.retainUserData ? "success" : "warning"](
          "Fresh Start requested",
          {
            description:
              result.freshStart.warning ??
              "The device removes OEM and user-installed applications on its next check-in.",
          },
        );
      }

      if (result.diagnostics)
        scope.toast.success("Diagnostics requested", {
          description:
            "The archive uploads quietly, appears here when ready and expires after 24 hours.",
        });

      await invalidate();
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceWindowsSecurity(scope.tenantId, scope.deviceId),
      });
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceWindowsDiagnostics(scope.tenantId, scope.deviceId),
      });
    },
  }));

  return {
    command,
    lockPin,
    manifestUrl,
    setManifestUrl,
    osUpdateAction,
    setOsUpdateAction,
    osUpdateDeadline,
    setOsUpdateDeadline,
    reset: () => {
      setLockPin(null);
      setManifestUrl("");
      setOsUpdateAction("InstallASAP");
      setOsUpdateDeadline("");
    },
  };
}

/** Audited recovery-secret reveals and their dialog state. */
export function useDeviceRecovery(scope: DeviceControllerScope) {
  const [recoveryDialogOpen, setRecoveryDialogOpen] = createSignal(false);
  const [recoveryKey, setRecoveryKey] = createSignal<string | null>(null);
  const [recoveryCopied, setRecoveryCopied] = createSignal(false);
  const [localAdminOpen, setLocalAdminOpen] = createSignal(false);
  const [localAdminPassword, setLocalAdminPassword] = createSignal<string | null>(null);

  const revealRecoveryKey = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => scope.enterprise.getDeviceRecoveryKey(scope.tenantId, scope.deviceId),
    onSuccess: (result) => {
      setRecoveryKey(result.recoveryKey);
      setRecoveryCopied(false);
    },
  }));

  const revealLocalAdmin = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => scope.enterprise.getDeviceLocalAdmin(scope.tenantId, scope.deviceId),
    onSuccess: (result) => setLocalAdminPassword(result.password),
  }));

  const openRecoveryDialog = () => {
    setRecoveryKey(null);
    setRecoveryCopied(false);
    setRecoveryDialogOpen(true);
  };

  const closeRecoveryDialog = () => {
    setRecoveryDialogOpen(false);
    setRecoveryKey(null);
    setRecoveryCopied(false);
  };

  const openLocalAdminDialog = () => {
    setLocalAdminPassword(null);
    setLocalAdminOpen(true);
  };

  const closeLocalAdminDialog = () => {
    setLocalAdminOpen(false);
    setLocalAdminPassword(null);
  };

  const copyRecoveryKey = async () => {
    const key = recoveryKey();

    if (!key) return;

    setRecoveryCopied(await copyToClipboard(key, "Recovery key"));
  };

  return {
    recoveryDialogOpen,
    setRecoveryDialogOpen,
    recoveryKey,
    setRecoveryKey,
    recoveryCopied,
    setRecoveryCopied,
    localAdminOpen,
    setLocalAdminOpen,
    localAdminPassword,
    setLocalAdminPassword,
    revealRecoveryKey,
    revealLocalAdmin,
    openRecoveryDialog,
    closeRecoveryDialog,
    openLocalAdminDialog,
    closeLocalAdminDialog,
    copyRecoveryKey,
  };
}

/** Delete/unenroll/revoke confirmation flow and the escrow presence check. */
export function useDeviceDestructiveActions(
  scope: DeviceControllerScope,
  options: {
    readonly row: () => { readonly proto?: string; readonly name?: string } | undefined;
    readonly writable: () => boolean;
    readonly canHandover: () => boolean;
    readonly invalidate: () => Promise<void>;
    readonly navigate: (path: string) => void;
    readonly secretSummary: (kinds: ReadonlyArray<string>) => string;
  },
) {
  /**
   * Presence-only secret check. It is a separate read so the device payload
   * (and every list row) stays out of the escrow table.
   */
  const handoverImpact = useQuery(() => ({
    queryKey: ["enterprise", "device-handover-impact", scope.tenantId, scope.deviceId] as const,
    queryFn: () =>
      scope.enterprise.deviceHandoverImpact(scope.tenantId, scope.deviceId ? [scope.deviceId] : []),
    enabled: Boolean(scope.tenantId && scope.deviceId && options.writable()),
  }));

  const [confirmAction, setConfirmAction] = createSignal<"unenroll" | "delete" | "revoke" | null>(
    null,
  );
  const [confirmName, setConfirmName] = createSignal("");
  const [handoverOpen, setHandoverOpen] = createSignal(false);

  /** Secret kinds the delete flow must warn about, from presence metadata. */
  const escrowedSecretKinds = () =>
    options.writable() ? (settledQueryData(handoverImpact)?.devices[0]?.secretKinds ?? []) : [];

  const closeConfirm = () => {
    setConfirmName("");
    setConfirmAction(null);
  };

  // Destructive actions close the confirm dialog only after success; on error
  // the dialog stays open so its `ErrorText` is visible.
  const unenroll = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => scope.enterprise.deviceUnenroll(scope.tenantId, scope.deviceId),
    onMutate: async () => {
      const restore = await optimisticallyPatchItem(
        scope.queryClient,
        scope.tenantId!,
        "device",
        scope.deviceId!,
        { status: "unenrolling" },
      );

      // The confirm dialog dismisses on submit; a failure reopens the state
      // with the row restored and the error toast names the reason.
      closeConfirm();

      return { restore };
    },
    onSuccess: () => void options.invalidate(),
    onError: (error: unknown, _payload: void, context: { restore: () => void } | undefined) => {
      context?.restore();
      scope.toast.error("Could not unenroll the device", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const revokeIdentity = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => scope.enterprise.revokeDeviceIdentity(scope.tenantId, scope.deviceId),
    onSuccess: async () => {
      await options.invalidate();
      closeConfirm();
    },
  }));

  const remove = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      scope.enterprise.deleteDevices(scope.tenantId, scope.deviceId ? [scope.deviceId] : []),
    onMutate: async () => {
      const ids = scope.deviceId ? [scope.deviceId] : [];
      const restore = await optimisticallyRemoveDevices(scope.queryClient, scope.tenantId!, ids);

      closeConfirm();
      options.navigate(`/t/${scope.tenantId}/devices`);

      return { restore };
    },
    onSuccess: () => void options.invalidate(),
    onError: (error: unknown, _payload: void, context: { restore: () => void } | undefined) => {
      context?.restore();
      scope.toast.error("Could not delete the device", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const confirmDescription = () =>
    Match.value(confirmAction()).pipe(
      Match.when("delete", () => {
        const base =
          options.row()?.proto === "android"
            ? "The device is removed from the tenant and this device's Google Enterprise record is deleted, which removes Android Device Policy and the work data it manages. The record and its history are removed from Mattrax. This cannot be undone."
            : "The device record and its history will be permanently removed. This cannot be undone.";

        if (escrowedSecretKinds().length === 0) return base;

        return `${base} Deleting also permanently destroys the escrowed ${options.secretSummary(
          escrowedSecretKinds(),
        )}. Hand the device over first if you may need them.`;
      }),
      Match.when(
        "revoke",
        () =>
          "The SCEP identity certificates issued to this device will be revoked. The device cannot renew them and may need to re-enroll.",
      ),
      Match.orElse(() =>
        options.row()?.proto === "android"
          ? "Mattrax deletes this device's Google Enterprise record, which removes Android Device Policy and the work data it manages. To let an employee keep the device for personal use, use Relinquish ownership in Remote actions instead."
          : "The device will be asked to remove its management profile.",
      ),
    );

  const confirmLabel = () =>
    Match.value(confirmAction()).pipe(
      Match.when("delete", () => "Delete device"),
      Match.when("revoke", () => "Revoke identity"),
      Match.orElse(() => "Unenroll device"),
    );

  const confirmPending = () => unenroll.isPending || remove.isPending || revokeIdentity.isPending;

  /** A device with escrowed secrets cannot be deleted without the export right. */
  const deleteBlocked = () =>
    confirmAction() === "delete" && escrowedSecretKinds().length > 0 && !options.canHandover();

  /** Never offer delete before the presence check has answered. */
  const deleteCheckBlocked = () =>
    confirmAction() === "delete" && (handoverImpact.isPending || handoverImpact.isError);

  const confirmDestructive = () => {
    const action = confirmAction();

    if (!action) return;

    if (deleteBlocked()) return;

    if (action === "delete") void remove.mutate();
    else if (action === "revoke") void revokeIdentity.mutate();
    else void unenroll.mutate();
  };

  const reset = () => {
    closeConfirm();
    setHandoverOpen(false);
  };

  return {
    handoverImpact,
    escrowedSecretKinds,
    confirmAction,
    setConfirmAction,
    confirmName,
    setConfirmName,
    handoverOpen,
    setHandoverOpen,
    closeConfirm,
    unenroll,
    revokeIdentity,
    remove,
    confirmDescription,
    confirmLabel,
    confirmPending,
    deleteBlocked,
    deleteCheckBlocked,
    confirmDestructive,
    reset,
  };
}

/** Management name, asset tag, notes and the optional device-name push. */
export function useDeviceDetails(
  scope: DeviceControllerScope,
  options: {
    readonly row: () => DeviceRow | undefined;
    readonly rowSnapshot: () => DeviceRow | undefined;
    readonly isPlaceholderData: () => boolean;
    readonly dataUpdatedAt: () => number;
    readonly canApplyName: () => boolean;
    readonly writable: () => boolean;
    readonly invalidate: () => Promise<void>;
  },
) {
  const [name, setName] = createSignal("");
  const [assetTag, setAssetTag] = createSignal("");
  const [notes, setNotes] = createSignal("");
  const [applyName, setApplyName] = createSignal(false);
  const [editOpen, setEditOpen] = createSignal(false);

  /**
   * Supervision is not reported by Apple, so the option starts off and only a
   * stored `true` turns it on. User Enrollment is excluded by the action.
   */
  const currentApplyName = () => defaultApplyNameToDevice(options.row()?.namePushEnabled);

  let seededDeviceId: string | undefined;

  createEffect(
    () => {
      const snapshot = options.rowSnapshot();

      return {
        id: snapshot?.id,
        placeholder: options.isPlaceholderData(),
        updatedAt: options.dataUpdatedAt(),
        device: snapshot,
      };
    },
    (value) => {
      if (!value.device || value.placeholder || seededDeviceId === value.id) return;

      seededDeviceId = value.id;
      const device = value.device;
      setName(device.name);
      setAssetTag(device.assetTag ?? "");
      setNotes(device.notes ?? "");
      setApplyName(defaultApplyNameToDevice(device.namePushEnabled));
    },
  );

  /**
   * Queue Apple's `Settings`/`DeviceName` command. Kept separate from the
   * rename so a failed push is reported on its own and never rolls back the
   * management name the administrator just saved.
   */
  const applyNameToDevice = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (deviceName: string) =>
      scope.enterprise.deviceAction(scope.tenantId, scope.deviceId, {
        action: "set-device-name",
        deviceName,
      }),
    onSuccess: async (_result, deviceName) => {
      scope.toast.success("Device name queued", {
        description: `"${deviceName}" will be applied the next time the device checks in. Follow it under Command history.`,
      });
      await options.invalidate();
    },
    onError: (error) => {
      scope.toast.error("Could not apply the device name", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      scope.enterprise.patchDevice(scope.tenantId, scope.deviceId, {
        name: name(),
        assetTag: assetTag() || null,
        notes: notes() || null,
        ...(options.canApplyName() ? { applyNameToDevice: applyName() } : {}),
      }),
    onMutate: async () => {
      // Capture the pre-save values before the optimistic write. Reading the
      // row in onSuccess compares against the optimistic name and loses the
      // fact that the operator renamed the device.
      const previousName = options.rowSnapshot()?.name ?? null;
      const previousApplyName = defaultApplyNameToDevice(options.rowSnapshot()?.namePushEnabled);

      const restore = await optimisticallyPatchItem(
        scope.queryClient,
        scope.tenantId!,
        "device",
        scope.deviceId!,
        { name: name(), assetTag: assetTag() || null, notes: notes() || null },
      );

      // The dialog closes on submit; the header already shows the new values.
      setEditOpen(false);

      return { restore, previousName, previousApplyName };
    },
    onSuccess: (_result, _payload, context) => {
      scope.toast.success("Device details saved");

      // The rename is already committed. Push it separately so a command
      // failure cannot undo or hide the saved name; the check-in opt-in is
      // the durable retry path. Saving an unrelated field must not queue a
      // command unless the name changed or the option was just turned on.
      if (
        shouldQueueDeviceNamePush({
          supported: options.canApplyName(),
          applyName: applyName(),
          submittedName: name(),
          previousName: context?.previousName,
          previousApplyName: context?.previousApplyName,
        })
      )
        void applyNameToDevice.mutate(name().trim());

      void options.invalidate();
    },
    onError: (error, _payload, context) => {
      context?.restore();
      scope.toast.error("Could not save device details", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const detailsDirty = () =>
    editOpen() &&
    options.writable() &&
    Boolean(options.row()) &&
    (name() !== options.row()!.name ||
      assetTag() !== (options.row()!.assetTag ?? "") ||
      notes() !== (options.row()!.notes ?? "") ||
      (options.canApplyName() && applyName() !== currentApplyName()));

  return {
    name,
    setName,
    assetTag,
    setAssetTag,
    notes,
    setNotes,
    applyName,
    setApplyName,
    editOpen,
    setEditOpen,
    currentApplyName,
    applyNameToDevice,
    save,
    detailsDirty,
  };
}

/** Apple shared-device lock screen override and its delivery state. */
export function useDeviceLockScreen(
  scope: DeviceControllerScope,
  options: {
    readonly row: () => DeviceRow | undefined;
    readonly rowSnapshot: () => DeviceRow | undefined;
    readonly isPlaceholderData: () => boolean;
    readonly dataUpdatedAt: () => number;
    readonly supports: (action: DeviceActionName) => boolean;
    readonly invalidate: () => Promise<void>;
  },
) {
  const [lockScreenMessage, setLockScreenMessage] = createSignal("");
  const [lockScreenIncludeAssetTag, setLockScreenIncludeAssetTag] = createSignal(false);

  let seededDeviceId: string | undefined;

  createEffect(
    () => {
      const snapshot = options.rowSnapshot();

      return {
        id: snapshot?.id,
        placeholder: options.isPlaceholderData(),
        updatedAt: options.dataUpdatedAt(),
        device: snapshot,
      };
    },
    (value) => {
      if (!value.device || value.placeholder || seededDeviceId === value.id) return;

      seededDeviceId = value.id;
      setLockScreenMessage(value.device.effectiveLockScreenMessage ?? "");
      setLockScreenIncludeAssetTag(value.device.effectiveLockScreenIncludeAssetTag ?? false);
    },
  );

  const supported = () => options.supports("set-lock-screen-message");
  const desiredMessage = () => options.row()?.effectiveLockScreenMessage ?? "";
  const desiredInclude = () => options.row()?.effectiveLockScreenIncludeAssetTag ?? false;

  const dirty = () =>
    Boolean(options.row()) &&
    (lockScreenMessage().trim() !== desiredMessage() ||
      lockScreenIncludeAssetTag() !== desiredInclude());

  const problem = () => {
    const device = options.row();

    if (!device) return null;
    if (!lockScreenMessage().trim()) return "Enter a lock screen message.";
    if (lockScreenMessage().trim().length > APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH)
      return `The lock screen message must be at most ${APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH} characters.`;
    if (lockScreenIncludeAssetTag() && !device.assetTag?.trim())
      return "This device has no asset tag. Add one in Edit details, or turn off Include asset tag.";

    return null;
  };

  const decodeLockScreenDelivery = Schema.decodeUnknownOption(DeviceLockScreenDelivery);

  const latestLockScreenCommand = () =>
    Option.getOrUndefined(decodeLockScreenDelivery(options.row()?.lockScreenDelivery));

  /**
   * Persist the per-device override and install Apple's shared-device lock
   * screen profile. The API stores the same values, so the check-in re-applies
   * them even if this request's command expires.
   */
  const applyLockScreenMessage = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (input: { message: string; includeAssetTag: boolean }) =>
      scope.enterprise.deviceAction(scope.tenantId, scope.deviceId, {
        action: "set-lock-screen-message",
        lockScreenMessage: input.message,
        lockScreenIncludeAssetTag: input.includeAssetTag,
      }),
    onSuccess: async () => {
      scope.toast.success("Lock screen message queued", {
        description:
          "The message will be applied the next time the device checks in. Follow the command under Command history.",
      });
      await options.invalidate();
    },
    onError: (error) => {
      scope.toast.error("Could not apply the lock screen message", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  /** Drop the per-device override so the policy default (if any) applies again. */
  const clearLockScreenOverride = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      scope.enterprise.patchDevice(scope.tenantId, scope.deviceId, {
        lockScreenMessage: null,
        lockScreenIncludeAssetTag: null,
      }),
    onSuccess: async () => {
      scope.toast.success("Using the policy default", {
        description:
          "If this policy has a default it applies; otherwise the lock screen profile is removed on the next check-in.",
      });
      await options.invalidate();

      // The editor is seeded from the effective message, so reseed it from the
      // refreshed row instead of leaving the cleared override on screen.
      const refreshed = options.rowSnapshot();
      setLockScreenMessage(refreshed?.effectiveLockScreenMessage ?? "");
      setLockScreenIncludeAssetTag(refreshed?.effectiveLockScreenIncludeAssetTag ?? false);
    },
    onError: (error) => {
      scope.toast.error("Could not clear the lock screen message", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  return {
    lockScreenMessage,
    setLockScreenMessage,
    lockScreenIncludeAssetTag,
    setLockScreenIncludeAssetTag,
    lockScreenSupported: supported,
    lockScreenDirty: dirty,
    lockScreenProblem: problem,
    latestLockScreenCommand,
    applyLockScreenMessage,
    clearLockScreenOverride,
  };
}

/** Sync request for the device header. */
export function useDeviceSync(scope: DeviceControllerScope, invalidate: () => Promise<void>) {
  const sync = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => scope.enterprise.deviceAction(scope.tenantId, scope.deviceId),
    onSuccess: () => {
      scope.toast.success("Sync requested", {
        description: "The device checks in for pending commands on its next contact.",
      });
      void invalidate();
    },
    onError: (error) =>
      scope.toast.error("Could not request a sync", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      }),
  }));

  return sync;
}

/** Apple Business Manager assignment and ADE profile link for one serial. */
export function useDeviceAbm(
  scope: DeviceControllerScope,
  serial: () => string | undefined,
  enabled: () => boolean,
) {
  const abmConfig = useQuery(() => ({
    ...scope.enterpriseQueries.abm(scope.tenantId),
    enabled: enabled(),
  }));
  const [configured, setConfigured] = createSignal(false);

  createEffect(
    () => settledQueryData(abmConfig)?.configured === true,
    (value) => {
      setConfigured(value);
    },
  );

  // A tenant without an ABM credential has no inventory to look a serial up
  // in; skipping the request keeps the console free of expected 404s.
  const abmDevice = useQuery(() => ({
    ...scope.enterpriseQueries.abmDevice(scope.tenantId, serial()),
    enabled: enabled() && Boolean(serial()) && configured(),
  }));

  const [adeUrl, setAdeUrl] = createSignal<string | null>(null);

  const assignAbm = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => {
      const value = serial();

      if (!value) throw new Error("This device has no serial number.");

      return scope.enterprise.assignAbmDevice(scope.tenantId, value);
    },
    onSuccess: async () => {
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.abmDevice(scope.tenantId, serial()),
      });
      await scope.queryClient.invalidateQueries({
        queryKey: enterpriseKeys.abm(scope.tenantId),
      });
    },
  }));

  const adeProfile = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => {
      const value = serial();

      if (!value) throw new Error("This device has no serial number.");

      return scope.enterprise.getAbmDeviceProfileUrl(scope.tenantId, value);
    },
    onSuccess: (result) => setAdeUrl(result.url),
  }));

  const reset = () => setAdeUrl(null);

  return { abmConfig, configured, abmDevice, adeUrl, assignAbm, adeProfile, reset };
}

/** Windows enrollment/policy faults for the overview card. */
export function useDeviceWindowsFailures(
  scope: DeviceControllerScope,
  platform: () => string | undefined,
) {
  const windowsFailures = useQuery(() => ({
    ...scope.enterpriseQueries.deviceWindowsFailures(scope.tenantId, scope.deviceId),
    // Never fetch the history for a non-Windows device: the section does not
    // render and the endpoint would return nothing useful.
    enabled: platform() === "win",
  }));

  return windowsFailures;
}

/** Effective policy and its decoded shape for the Scope tab. */
export function useDeviceEffectivePolicy(scope: DeviceControllerScope) {
  const effectivePolicy = useQuery(() =>
    scope.enterpriseQueries.deviceEffectivePolicy(scope.tenantId, scope.deviceId),
  );

  const resolved = () =>
    Option.getOrUndefined(decodeEffectivePolicy(settledQueryData(effectivePolicy)));

  const loaded = () => settledQueryData(effectivePolicy) !== undefined;

  return { effectivePolicy, resolved, loaded };
}

/**
 * Lost Mode drafts. Seeded from the first authoritative row, not the cached
 * list placeholder: the summary payload has no `apple.lostMode`, so seeding
 * there would leave an existing message blank.
 */
export function useDeviceLostMode(options: {
  readonly deviceId: () => string | undefined;
  readonly isPlaceholderData: () => boolean;
  readonly lostMode: () => LostModeState;
}) {
  const [lostModeMessage, setLostModeMessage] = createSignal("");
  const [lostModePhone, setLostModePhone] = createSignal("");
  const [lostModeFootnote, setLostModeFootnote] = createSignal("");
  let seededDeviceId: string | undefined;

  createEffect(
    () => ({
      id: options.deviceId(),
      placeholder: options.isPlaceholderData(),
      mode: options.lostMode(),
    }),
    (value) => {
      if (!value.id || value.placeholder || seededDeviceId === value.id) return;

      seededDeviceId = value.id;
      setLostModeMessage(value.mode?.message ?? "");
      setLostModePhone(value.mode?.phone ?? "");
      setLostModeFootnote(value.mode?.footnote ?? "");
    },
  );

  return {
    lostModeMessage,
    setLostModeMessage,
    lostModePhone,
    setLostModePhone,
    lostModeFootnote,
    setLostModeFootnote,
  };
}

/** Manual/dynamic group membership, resolved through the tenant device search. */
export function useDeviceScope(
  scope: DeviceControllerScope,
  options: {
    readonly membershipTerm: () => string | undefined;
    readonly enabled: () => boolean;
    readonly directoryEnabled: () => boolean;
    readonly writable: () => boolean;
    readonly invalidate: () => Promise<void>;
  },
) {
  const groupsKey = () =>
    [...enterpriseKeys.item(scope.tenantId, "device", scope.deviceId), "groups"] as const;

  const groupMemberships = useQuery(() => ({
    queryKey: [
      ...enterpriseKeys.item(scope.tenantId, "device", scope.deviceId),
      "groups",
      options.membershipTerm() ?? "",
    ],
    queryFn: async (): Promise<{ resolved: boolean; groups: readonly GroupMembership[] }> => {
      const term = options.membershipTerm();

      if (!term) return { resolved: true, groups: [] };

      const result = await scope.enterprise.searchDevices(scope.tenantId, { q: term, limit: 200 });
      const match = result.devices.find((candidate) => candidate.id === scope.deviceId);

      return match ? { resolved: true, groups: match.groups } : { resolved: false, groups: [] };
    },
    enabled:
      options.enabled() && Boolean(scope.tenantId && scope.deviceId && options.membershipTerm()),
  }));

  const [optimisticMemberships, setOptimisticMemberships] = createOptimistic<
    GroupMembershipState | undefined
  >(undefined);
  const [membershipBusyOverlay, setMembershipBusyOverlay] = createOptimistic(false);

  const membershipState = () => optimisticMemberships() ?? settledQueryData(groupMemberships);

  // One bounded, searchable page instead of the whole tenant group list.
  const groupDirectory = useQuery(() => ({
    queryKey: enterpriseKeys.deviceGroupScopeDirectory(scope.tenantId),
    queryFn: () => scope.enterprise.searchGroups(scope.tenantId, { limit: 200 }),
    enabled: options.directoryEnabled(),
  }));

  const knownGroup = (id: string) =>
    settledQueryData(groupDirectory)?.groups.find((group) => group.id === id);

  const membershipRows = () =>
    (membershipState()?.groups ?? []).map((group) => ({
      ...group,
      kind: group.source === "directory" ? ("directory" as const) : knownGroup(group.id)?.kind,
    }));

  const assignedGroupIds = () => new Set((membershipState()?.groups ?? []).map((g) => g.id));

  const groupDirectoryTotal = () => settledQueryData(groupDirectory)?.total ?? 0;

  const joinableGroups = () =>
    (settledQueryData(groupDirectory)?.groups ?? []).filter(
      (group) =>
        group.kind !== "dynamic" && !group.directoryGroupId && !assignedGroupIds().has(group.id),
    );

  const [selectedGroupId, setSelectedGroupId] = createSignal("");

  const snapshotGroups = () => {
    const previous = scope.queryClient.getQueriesData<GroupMembershipState>({
      queryKey: groupsKey(),
    });

    void scope.queryClient.cancelQueries({ queryKey: groupsKey() });

    return () => {
      for (const [key, data] of previous) scope.queryClient.setQueryData(key, data);
    };
  };

  const invalidateGroups = async () => {
    await scope.queryClient.invalidateQueries({
      queryKey: [...enterpriseKeys.item(scope.tenantId, "device", scope.deviceId), "groups"],
    });
    await scope.queryClient.invalidateQueries({
      queryKey: enterpriseKeys.list(scope.tenantId, "group"),
    });
    await options.invalidate();
  };

  // Solid Query mutations do not supply React-style onMutate context, so each
  // flight keeps the cache rollback that onError must run.
  let membershipMutationInFlight = false;
  let restoreGroupAdd: (() => void) | undefined;

  const addToGroup = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (groupId: string) =>
      scope.enterprise.saveGroup(scope.tenantId, groupId, {
        membership: { assign: { devices: [scope.deviceId!] } },
      }),
    onMutate: (groupId) => {
      setMembershipBusyOverlay(true);
      const name = knownGroup(groupId)?.name ?? groupId;
      restoreGroupAdd = snapshotGroups();
      const current = scope.queryClient.getQueryData<GroupMembershipState>([
        ...groupsKey(),
        options.membershipTerm() ?? "",
      ]) ?? { resolved: true, groups: [] };

      setOptimisticMemberships({
        ...current,
        groups: current.groups.some((group) => group.id === groupId)
          ? current.groups
          : [...current.groups, { id: GroupId.fromParam(groupId), name }],
      });

      scope.queryClient.setQueriesData(
        { queryKey: groupsKey() },
        (current: GroupMembershipState | undefined) =>
          current && !current.groups.some((group) => group.id === groupId)
            ? { ...current, groups: [...current.groups, { id: groupId, name }] }
            : current,
      );
    },
    onSuccess: () => {
      membershipMutationInFlight = false;
      restoreGroupAdd = undefined;
      setSelectedGroupId("");
      scope.toast.success("Device added to group");
      void invalidateGroups();
    },
    onError: (error: unknown, _groupId: string) => {
      membershipMutationInFlight = false;
      restoreGroupAdd?.();
      restoreGroupAdd = undefined;
      scope.toast.error("Could not add the device to the group", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  let restoreGroupRemove: (() => void) | undefined;

  const removeFromGroup = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (groupId: string) =>
      scope.enterprise.saveGroup(scope.tenantId, groupId, {
        membership: { unassign: { devices: [scope.deviceId!] } },
      }),
    onMutate: (groupId) => {
      setMembershipBusyOverlay(true);
      restoreGroupRemove = snapshotGroups();
      const current = scope.queryClient.getQueryData<GroupMembershipState>([
        ...groupsKey(),
        options.membershipTerm() ?? "",
      ]) ?? { resolved: true, groups: [] };

      setOptimisticMemberships({
        ...current,
        groups: current.groups.filter((group) => group.id !== groupId),
      });

      scope.queryClient.setQueriesData(
        { queryKey: groupsKey() },
        (current: GroupMembershipState | undefined) =>
          current
            ? { ...current, groups: current.groups.filter((group) => group.id !== groupId) }
            : current,
      );
    },
    onSuccess: () => {
      membershipMutationInFlight = false;
      restoreGroupRemove = undefined;
      scope.toast.success("Device removed from group");
      void invalidateGroups();
    },
    onError: (error: unknown, _groupId: string) => {
      membershipMutationInFlight = false;
      restoreGroupRemove?.();
      restoreGroupRemove = undefined;
      scope.toast.error("Could not remove the device from the group", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const membershipBusy = () =>
    membershipBusyOverlay() || addToGroup.isPending || removeFromGroup.isPending;

  const startAddToGroup = (groupId: string) => {
    if (!groupId || membershipMutationInFlight) return;

    membershipMutationInFlight = true;
    void addToGroup.mutate(groupId);
  };

  const startRemoveFromGroup = (groupId: string) => {
    if (membershipMutationInFlight) return;

    membershipMutationInFlight = true;
    void removeFromGroup.mutate(groupId);
  };

  const reset = () => setSelectedGroupId("");

  return {
    groupMemberships,
    membershipState,
    groupDirectory,
    groupDirectoryTotal,
    membershipRows,
    assignedGroupIds,
    joinableGroups,
    selectedGroupId,
    setSelectedGroupId,
    addToGroup,
    removeFromGroup,
    membershipBusy,
    startAddToGroup,
    startRemoveFromGroup,
    reset,
  };
}
