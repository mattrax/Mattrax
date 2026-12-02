import { DeviceId } from "@mattrax/crypto";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import {
  APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH,
  DeviceAppleState,
  DeviceActionNameList,
  DeviceLocalAccount,
  DeviceRow,
  normalizeDeviceCommandStatus,
} from "@mattrax/enterprise-domain/client";
import type { DeviceActionName, AttributeDefinitionRow } from "@mattrax/enterprise-domain/client";
import {
  APPLE_WATCH_MANAGEMENT_LIMITATIONS,
  isAppleWatchDevice,
} from "@mattrax/enterprise-domain/client";
import { Option, Schema } from "effect";
import { createEffect, createSignal, Errored, For, Loading, Show } from "solid-js";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { Input } from "@mattrax/ui";
import {
  Card,
  CardContent,
  CheckboxField,
  NativeSelect,
  Tabs,
  TabsList,
  TabsPanel,
  TabsTab,
  Textarea,
} from "@mattrax/ui";
import {
  CircleAlert,
  RefreshCw,
  Laptop,
  MonitorSmartphone,
  Settings as SettingsIcon,
  Smartphone,
} from "~/components/ui/app-icons";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { entitySummaryPlaceholder } from "~/lib/enterprise/entity-cache";
import { routes } from "~/lib/routes";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { commandStatusTone } from "~/lib/device-activity";
import {
  appleDeviceArtworkUrl,
  appleWarrantyUrl,
  DEVICE_ARTWORK_WIDTH,
} from "~/lib/device-artwork";
import { reportRenderFailure } from "~/components/error-boundary";
import TimeHoverCard from "~/components/time-hover-card";
import { raisedFailure } from "~/lib/errors";
import { decodeSoftwareUpdate, isMacOsUpdateTracked } from "~/lib/software-updates";
import { softwareUpdateReason } from "@mattrax/enterprise-domain/client";
import { decodeOsCompliance } from "~/lib/os-compliance";
import { useDevicePageDeps } from "./device-page-deps";
import AbmPanel from "./detail/panels/abm-panel";
import { ActivityPanel } from "./detail/panels/activity-panel";
import CommandHistoryPanel from "./detail/panels/command-history-panel";
import EffectivePolicyPanel from "./detail/panels/effective-policy-panel";
import EntraCompliancePanel from "./detail/panels/entra-compliance-panel";
import GroupsPanel from "./detail/panels/groups-panel";
import HealthPanel from "./detail/panels/health-panel";
import SecurityPanel from "./detail/panels/security-panel";
import LostModePanel from "./detail/panels/lost-mode-panel";
import RemoteActionsPanel from "./detail/panels/remote-actions-panel";
import UsersPanel from "./detail/panels/users-panel";
import {
  useAppleUserChannels,
  useDeviceActivity,
  useDeviceApplications,
  useDeviceAbm,
  useDeviceDestructiveActions,
  useDeviceDetails,
  useDeviceEffectivePolicy,
  useDeviceHealth,
  useDeviceLockScreen,
  useDeviceLostMode,
  useDeviceRecovery,
  useDeviceRemoteActions,
  useDeviceScope,
  useDeviceSync,
  useDeviceUsers,
  useDeviceWindowsFailures,
} from "./detail/controllers";
import {
  Chip,
  DetailCard,
  DeviceHealthTag,
  DeviceStatusTag,
  MetaRow,
  formatArchiveBytes,
  windowsFailureTone,
} from "./detail/device-detail-ui";
import { settledQueryData } from "~/lib/settled-query-data";
import { createQueryVersion, memoizeByVersion } from "~/lib/decode-memo";
import type { ChipTone } from "./detail/device-detail-ui";

const ACTIVITY_PAGE_SIZE = 50;

/** The command endpoint returns the newest 200 rows; page them on the client. */
const COMMAND_FETCH_LIMIT = 200;

const COMMAND_PAGE_SIZE = 20;

const isString = Schema.is(Schema.String);

function WindowsSecretPrompt(): string | undefined {
  const reason = window.prompt(
    "Why are you reading this secret? The reason is recorded in the device audit log.",
  );

  if (reason === null) return undefined;

  if (reason.trim().length < 5) {
    window.alert("Give a reason of at least 5 characters.");
    return undefined;
  }

  return reason.trim();
}

/**
 * Windows security state that is not part of the generic device row: LAPS
 * policy and password age, BitLocker escrow coverage, rotation state and the
 * short-lived diagnostic archive list. Secret values are fetched only by an
 * explicit, audited reveal and are never kept in the query cache.
 */
function WindowsSecurityCard(props: {
  tenantId: string | undefined;
  deviceId: string | undefined;
  canCommand: boolean;
  canReveal: boolean;
}) {
  // Test seam: lookups and presentational helpers come from the page context.
  const deps = useDevicePageDeps();
  const { enterprise, enterpriseQueries } = deps;
  const { ErrorText, QueryError, SkeletonRows } = deps.common;
  const queryClient = useQueryClient();
  const [revealed, setRevealed] = createSignal<string | null>(null);

  const security = useQuery(() =>
    enterpriseQueries.deviceWindowsSecurity(props.tenantId, props.deviceId),
  );

  const diagnostics = useQuery(() =>
    enterpriseQueries.deviceWindowsDiagnostics(props.tenantId, props.deviceId),
  );

  const refresh = async () => {
    await queryClient.invalidateQueries({
      queryKey: enterpriseKeys.deviceWindowsSecurity(props.tenantId, props.deviceId),
    });
    await queryClient.invalidateQueries({
      queryKey: enterpriseKeys.deviceWindowsDiagnostics(props.tenantId, props.deviceId),
    });
  };

  const revealLaps = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (reason: string) =>
      enterprise.getDeviceLapsPassword(props.tenantId, props.deviceId, reason),
    onSuccess: async (response) => {
      const result = response.body;
      setRevealed(
        "Local administrator: " +
          result.username +
          "\nPassword: " +
          result.password +
          (result.expired
            ? "\n\nWarning: this password is past the policy age and may no longer work."
            : ""),
      );
      await refresh();
    },
  }));

  const revealBitlocker = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (input: { keyId: string; reason: string }) =>
      enterprise.revealDeviceBitlockerKey(
        props.tenantId,
        props.deviceId,
        input.keyId,
        input.reason,
      ),
    onSuccess: async (response) => {
      const result = response.body;
      setRevealed(
        "BitLocker recovery key (" +
          result.volumeType +
          ")\nKey ID: " +
          result.keyId +
          "\nKey: " +
          result.recoveryKey,
      );
      await refresh();
    },
  }));

  const rotateBitlocker = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.deviceAction(props.tenantId, props.deviceId, {
        action: "rotate-bitlocker-key",
      }),
    onSuccess: refresh,
  }));

  const rotateLaps = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.deviceAction(props.tenantId, props.deviceId, {
        action: "rotate-local-admin-password",
      }),
    onSuccess: refresh,
  }));

  const collectDiagnostics = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.deviceAction(props.tenantId, props.deviceId, {
        action: "collect-diagnostics",
      }),
    onSuccess: refresh,
  }));

  return (
    <DetailCard
      title="Windows security"
      description="Windows LAPS, BitLocker escrow and diagnostic archives. Secrets are revealed only through an audited, step-up request."
      action={
        <Show
          when={
            props.canCommand &&
            settledQueryData(security)?.laps.configured &&
            settledQueryData(security)?.laps.backupDirectory !== "disabled"
          }
        >
          <Button
            variant="outline"
            size="sm"
            disabled={rotateLaps.isPending}
            onClick={() => {
              if (
                window.confirm(
                  "Rotate the Windows LAPS password now? Windows generates a new password on the next check-in; whether it is backed up depends on the LAPS policy's backup directory.",
                )
              )
                rotateLaps.mutate();
            }}
          >
            {rotateLaps.isPending ? "Rotating…" : "Rotate LAPS password"}
          </Button>
        </Show>
      }
    >
      <Show
        when={settledQueryData(security)}
        fallback={
          <Show when={security.isError} fallback={<SkeletonRows rows={5} />}>
            <QueryError error={security.error} onRetry={() => void security.refetch()} />
          </Show>
        }
      >
        {(state) => (
          <div class="space-y-4">
            <div>
              <div class="flex flex-wrap items-center justify-between gap-2">
                <h3 class="text-xs font-medium text-foreground">Windows LAPS</h3>
                <Chip
                  tone={
                    state().laps.passwordExpired
                      ? "warning"
                      : state().laps.configured
                        ? "success"
                        : "muted"
                  }
                >
                  {state().laps.passwordExpired
                    ? "Password expired"
                    : state().laps.configured
                      ? "Policy configured"
                      : "Not configured"}
                </Chip>
              </div>
              <dl class="mt-1">
                <MetaRow label="Policy">{state().laps.policyId ?? "None applies"}</MetaRow>
                <MetaRow label="Managed account">
                  {state().laps.accountName ?? "Built-in administrator"}
                </MetaRow>
                <MetaRow label="Backup directory">
                  {state().laps.backupDirectory ?? "Not configured"}
                </MetaRow>
                <MetaRow label="Password backed up">
                  <TimeHoverCard
                    label="Password backed up"
                    value={state().laps.passwordBackedUpAt}
                    display="local"
                    fallback="Not yet"
                    class="w-auto"
                  />
                </MetaRow>
                <MetaRow label="Next Entra refresh">
                  <TimeHoverCard
                    label="Next Entra refresh"
                    value={state().laps.passwordRefreshAt}
                    display="local"
                    fallback="Not reported"
                    class="w-auto"
                  />
                </MetaRow>
                <MetaRow label="Password age">
                  {state().laps.passwordAgeDays === null ||
                  state().laps.passwordAgeDays === undefined
                    ? "Unknown"
                    : state().laps.passwordAgeDays + " day(s)"}
                </MetaRow>
              </dl>
              <Show when={state().laps.reason}>
                {(reason) => (
                  <p class="mt-2 rounded-lg bg-surface p-2.5 text-xs text-muted-foreground">
                    {reason()}
                  </p>
                )}
              </Show>
              <Show when={state().laps.lastError}>
                {(error) => <p class="mt-2 text-xs text-warning">{error()}</p>}
              </Show>
              <div class="mt-2 flex flex-wrap gap-2">
                <Show when={props.canReveal && state().laps.retrievable}>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={revealLaps.isPending}
                    onClick={() => {
                      const reason = WindowsSecretPrompt();
                      if (reason) revealLaps.mutate(reason);
                    }}
                  >
                    {revealLaps.isPending ? "Reading…" : "Show local administrator password"}
                  </Button>
                </Show>
                <Show when={state().laps.rotationInProgress}>
                  <Chip tone="warning">Rotation in progress</Chip>
                </Show>
                <Show when={state().laps.resetStatus}>
                  {(status) => (
                    <span class="text-xs text-muted-foreground">Reset status: {status()}</span>
                  )}
                </Show>
              </div>
              <ErrorText error={revealLaps.error} />
            </div>

            <div class="border-t border-border pt-4">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <h3 class="text-xs font-medium text-foreground">BitLocker recovery</h3>
                <Chip
                  tone={
                    !state().bitlocker.encrypted
                      ? "muted"
                      : state().bitlocker.keys.length > 0
                        ? "success"
                        : "warning"
                  }
                >
                  {!state().bitlocker.encrypted
                    ? "Not encrypted"
                    : state().bitlocker.keys.length > 0
                      ? state().bitlocker.keys.length + " key(s) escrowed"
                      : "No key escrowed"}
                </Chip>
              </div>
              <Show when={state().bitlocker.reason}>
                {(reason) => (
                  <p class="mt-2 rounded-lg bg-surface p-2.5 text-xs text-muted-foreground">
                    {reason()}
                  </p>
                )}
              </Show>
              <Show
                when={state().bitlocker.keys.length > 0}
                fallback={
                  <p class="mt-2 text-xs text-muted-foreground">
                    No recovery key is stored in Microsoft Entra ID. The device must be encrypted,
                    Entra joined or hybrid joined, and configured to back up BitLocker recovery
                    information to Entra.
                  </p>
                }
              >
                <ul class="mt-2 divide-y divide-border rounded-lg border border-border">
                  <For each={state().bitlocker.keys}>
                    {(key) => (
                      <li class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                        <span class="min-w-0">
                          <span class="block font-medium text-foreground">{key.volumeType}</span>
                          <span class="block truncate font-mono text-xs text-muted-foreground">
                            key {key.keyId} · {key.keyType} · captured{" "}
                            <TimeHoverCard
                              label="Key captured"
                              value={key.capturedAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </span>
                        </span>
                        <span class="flex items-center gap-2">
                          <Chip tone={key.health === "stale" ? "warning" : "muted"}>
                            {key.health === "stale"
                              ? "Stale · " + key.ageDays + "d"
                              : key.ageDays + "d"}
                          </Chip>
                          <span class="text-xs text-muted-foreground" title={key.source}>
                            {key.keyAvailable ? "cached" : "fetch on reveal"}
                          </span>
                          <Show when={props.canReveal}>
                            <Button
                              variant="outline"
                              size="sm"
                              disabled={revealBitlocker.isPending}
                              onClick={() => {
                                const reason = WindowsSecretPrompt();
                                if (reason) revealBitlocker.mutate({ keyId: key.id, reason });
                              }}
                            >
                              Reveal
                            </Button>
                          </Show>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
              <div class="mt-2 flex flex-wrap items-center gap-2">
                <Show
                  when={props.canCommand && state().bitlocker.encrypted && state().bitlocker.joined}
                >
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={rotateBitlocker.isPending || state().bitlocker.rotationInProgress}
                    onClick={() => {
                      if (
                        window.confirm(
                          "Rotate every BitLocker recovery password? The device queues RotateRecoveryPasswords; the new key is read from Microsoft Entra ID on the next sync.",
                        )
                      )
                        rotateBitlocker.mutate();
                    }}
                  >
                    {rotateBitlocker.isPending ? "Requesting…" : "Rotate BitLocker keys"}
                  </Button>
                </Show>
                <Show when={state().bitlocker.rotationStatus}>
                  {(status) => (
                    <span class="text-xs text-muted-foreground">Status: {status()}</span>
                  )}
                </Show>
                <Show when={state().bitlocker.lastRotationAt}>
                  {(at) => (
                    <span class="text-xs text-muted-foreground">
                      Key replaced{" "}
                      <TimeHoverCard
                        label="Key replaced"
                        value={at()}
                        display="local"
                        class="inline w-auto"
                      />
                    </span>
                  )}
                </Show>
                <Show when={state().bitlocker.lastSyncedAt}>
                  {(at) => (
                    <span class="text-xs text-muted-foreground">
                      Entra key list{" "}
                      <TimeHoverCard
                        label="Entra key list synced"
                        value={at()}
                        display="local"
                        class="inline w-auto"
                      />
                    </span>
                  )}
                </Show>
              </div>
              <ErrorText error={revealBitlocker.error ?? rotateBitlocker.error} />
            </div>

            <div class="border-t border-border pt-4">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <h3 class="text-xs font-medium text-foreground">Diagnostic archives</h3>
                <Show when={props.canCommand && settledQueryData(diagnostics)?.supported}>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={collectDiagnostics.isPending}
                    onClick={() => collectDiagnostics.mutate()}
                  >
                    {collectDiagnostics.isPending ? "Requesting…" : "Collect diagnostics"}
                  </Button>
                </Show>
              </div>
              <Show
                when={settledQueryData(diagnostics)}
                fallback={
                  <Show when={diagnostics.isError} fallback={<SkeletonRows rows={2} />}>
                    <QueryError
                      error={diagnostics.error}
                      onRetry={() => void diagnostics.refetch()}
                    />
                  </Show>
                }
              >
                {(list) => (
                  <Show
                    when={list().archives.length > 0}
                    fallback={
                      <p class="mt-2 text-xs text-muted-foreground">
                        {list().supported
                          ? "No diagnostic archives have been requested. Collection runs quietly and expires after 24 hours."
                          : (list().reason ??
                            "Diagnostic collection is unavailable on this device.")}
                      </p>
                    }
                  >
                    <ul class="mt-2 divide-y divide-border rounded-lg border border-border">
                      <For each={list().archives}>
                        {(archive) => (
                          <li class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                            <span>
                              <span class="block font-medium text-foreground">
                                <TimeHoverCard
                                  label="Archive requested"
                                  value={archive.requestedAt}
                                  display="local"
                                  class="w-auto"
                                />
                              </span>
                              <span class="block text-muted-foreground">
                                {archive.status} ·{" "}
                                {archive.sizeBytes
                                  ? formatArchiveBytes(archive.sizeBytes)
                                  : "size pending"}{" "}
                                · expires{" "}
                                <TimeHoverCard
                                  label="Archive expires"
                                  value={archive.expiresAt}
                                  display="local"
                                  class="inline w-auto"
                                />
                              </span>
                            </span>
                            <span class="flex items-center gap-2">
                              <Chip
                                tone={
                                  archive.status === "uploaded"
                                    ? "success"
                                    : archive.status === "failed"
                                      ? "danger"
                                      : "muted"
                                }
                              >
                                {archive.status}
                              </Chip>
                              <Show when={props.canCommand && archive.downloadPath}>
                                {(path) => (
                                  <a
                                    class="font-medium text-foreground underline underline-offset-2"
                                    href={path()}
                                  >
                                    Download
                                  </a>
                                )}
                              </Show>
                            </span>
                          </li>
                        )}
                      </For>
                    </ul>
                  </Show>
                )}
              </Show>
              <ErrorText error={collectDiagnostics.error} />
            </div>

            <Show when={revealed()}>
              {(value) => (
                <div class="rounded-lg border border-warning/30 bg-warning/[0.07] p-3">
                  <p class="whitespace-pre-wrap break-all font-mono text-xs text-foreground">
                    {value()}
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    class="mt-2"
                    onClick={() => setRevealed(null)}
                  >
                    Hide
                  </Button>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>
    </DetailCard>
  );
}

function DeviceGlyph(props: { proto: string }) {
  return (
    <Show
      when={props.proto === "apple"}
      fallback={
        <Show when={props.proto === "win"} fallback={<Smartphone class="size-9 sm:size-12" />}>
          <MonitorSmartphone class="size-9 sm:size-12" />
        </Show>
      }
    >
      <Laptop class="size-9 sm:size-12" />
    </Show>
  );
}

/**
 * The legacy device render, with the current platform glyph underneath while
 * the image loads (or permanently when there is no Apple artwork).
 */
function DeviceArtwork(props: { proto: string; modelIdentifier?: string | null; class?: string }) {
  const [loaded, setLoaded] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const url = () => appleDeviceArtworkUrl(props.proto, props.modelIdentifier);

  createEffect(
    () => url(),
    () => {
      setLoaded(false);
      setFailed(false);
    },
  );

  return (
    <div
      class={`relative flex size-28 shrink-0 items-center justify-center sm:size-40 ${
        props.class ?? ""
      }`}
      aria-hidden="true"
    >
      <span
        class={`absolute inset-0 flex items-center justify-center text-muted-foreground transition-opacity duration-200 ease-swift ${
          loaded() ? "opacity-0" : "opacity-100"
        }`}
      >
        <DeviceGlyph proto={props.proto} />
      </span>
      <Show when={failed() ? undefined : url()}>
        {(src) => (
          <img
            src={src()}
            alt=""
            width={DEVICE_ARTWORK_WIDTH}
            height={Math.round((DEVICE_ARTWORK_WIDTH * 1032) / 1688)}
            loading="lazy"
            decoding="async"
            class={`absolute inset-0 size-full object-contain transition-opacity duration-200 ease-swift ${
              loaded() ? "opacity-100" : "opacity-0"
            }`}
            onLoad={() => setLoaded(true)}
            onError={() => setFailed(true)}
          />
        )}
      </Show>
    </div>
  );
}

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, deviceId } = args.params;

    if (!tenantId || !deviceId) return;

    return preloadPageWithPermissions(args, [
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.item(tenantId, "device", deviceId)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.deviceUsers(tenantId, deviceId)),
      },
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.deviceApplications(tenantId, deviceId)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.deviceHealth(tenantId, deviceId)),
      },
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureInfiniteQueryData(
            enterpriseQueries.deviceActivity(tenantId, deviceId, ACTIVITY_PAGE_SIZE),
          ),
      },
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.deviceAppleUsers(tenantId, deviceId)),
      },
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.deviceCommands(tenantId, deviceId)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.attributes(tenantId)),
      },
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureQueryData(
            enterpriseQueries.deviceAttributeCollection(tenantId, deviceId),
          ),
      },
      {
        permission: "restricted_software.read",
        load: () =>
          queryClient.ensureQueryData(
            enterpriseQueries.deviceRestrictedSoftware(tenantId, deviceId),
          ),
      },
      {
        permission: "applications.read",
        load: () =>
          queryClient.ensureQueryData(enterpriseQueries.devicePatchStatus(tenantId, deviceId)),
      },
      {
        // Windows-only panels need the device row to know whether to open.
        permission: "devices.read",
        load: async () => {
          await queryClient.ensureQueryData(enterpriseQueries.item(tenantId, "device", deviceId));

          const row = queryClient.getQueryData<DeviceRow>(
            enterpriseKeys.item(tenantId, "device", deviceId),
          );

          if (row?.proto !== "win") return;

          await Promise.all([
            queryClient.ensureQueryData(
              enterpriseQueries.deviceWindowsFailures(tenantId, deviceId),
            ),
            queryClient.ensureQueryData(
              enterpriseQueries.deviceWindowsSecurity(tenantId, deviceId),
            ),
            queryClient.ensureQueryData(
              enterpriseQueries.deviceWindowsDiagnostics(tenantId, deviceId),
            ),
          ]);
        },
      },
      {
        // The ABM card only renders for an Apple serial.
        allPermissions: ["devices.read", "management.read"],
        load: async () => {
          await queryClient.ensureQueryData(enterpriseQueries.item(tenantId, "device", deviceId));

          const row = queryClient.getQueryData<DeviceRow>(
            enterpriseKeys.item(tenantId, "device", deviceId),
          );

          if (row?.proto !== "apple" || !row.serial) return;

          await Promise.all([
            queryClient.ensureQueryData(enterpriseQueries.abm(tenantId)),
            queryClient.ensureQueryData(enterpriseQueries.abmDevice(tenantId, row.serial)),
          ]);
        },
      },
    ]);
  },
};

export default function DeviceDetailPage() {
  const deps = useDevicePageDeps();
  const params = deps.router.useParams();
  const { Page, PageSkeleton } = deps.common;

  return (
    <Loading
      fallback={
        <Page wide>
          <PageSkeleton rows={8} />
        </Page>
      }
      on={[params.tenantId, params.deviceId]}
    >
      <DeviceDetailContent />
    </Loading>
  );
}

function DeviceDetailContent() {
  const deps = useDevicePageDeps();
  const { enterprise, enterpriseQueries, toast } = deps;
  const {
    DevicePresenceBadge,
    devicePresence,
    ErrorText,
    Field,
    Page,
    PageBreadcrumbs,
    PageSkeleton,
    PlatformBadge,
    PresenceDot,
    QueryError,
    SkeletonRows,
    usePresenceNow,
  } = deps.common;
  const { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } =
    deps.dialog;
  const { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } =
    deps.sheet;
  const DeviceHandoverDialog = deps.handover.DeviceHandoverDialog;
  const deviceHandoverSecretSummary = deps.handover.deviceHandoverSecretSummary;
  const Markdown = deps.markdown;
  const SoftwareUpdateTag = deps.softwareUpdate.SoftwareUpdateTag;
  const OsComplianceTag = deps.osCompliance;
  // Presence is a function of the clock, so a device drops offline after the
  // 15-minute window even if no new event arrives.
  const presenceNow = usePresenceNow();
  const params = deps.router.useParams();
  const navigate = deps.router.useNavigate();
  const queryClient = useQueryClient();
  const detailScope = {
    tenantId: params.tenantId,
    deviceId: params.deviceId,
    queryClient,
    enterprise,
    enterpriseQueries,
    toast,
  };
  const { can } = deps.permissions.useCan();
  // A list row is enough to paint the page, never enough to authorise a write
  // against detail-only fields. Wait for the authoritative response first.
  const writable = () => can("devices.write") && authoritativeLoaded();
  const canCommand = () => can("devices.command") && authoritativeLoaded();
  /** The server derives the legal action set from platform, status and reported capabilities. */
  const supports = (action: DeviceActionName) =>
    (decodeActions(row()?.actions) ?? []).includes(action);
  const canRevealKey = () => can("devices.recovery_key") && authoritativeLoaded();
  const canHandover = () => can("devices.handover") && authoritativeLoaded();

  const deviceKey = enterpriseKeys.item(params.tenantId, "device", params.deviceId);
  const device = useQuery(() => ({
    queryKey: deviceKey,
    queryFn: () => enterprise.get(params.tenantId, "device", params.deviceId),
    placeholderData: () =>
      entitySummaryPlaceholder(queryClient, params.tenantId, "device", params.deviceId),
  }));
  const authoritativeLoaded = () => device.dataUpdatedAt > 0 && !device.isPlaceholderData;

  // TanStack's Solid adapter reconciles responses into a projection store, so
  // the data proxy keeps its identity while its contents update. Cache decodes
  // by the query version instead of identity, and keep them per component so
  // two detail views cannot share a stale result.
  const decodeVersion = createQueryVersion(queryClient, deviceKey);
  const decodeRow = memoizeByVersion(decodeVersion, (data: unknown) => deps.decodeDeviceRow(data));
  const decodeSnapshot = memoizeByVersion(decodeVersion, (data: unknown) =>
    deps.decodeDeviceRow(data),
  );
  const decodeApple = memoizeByVersion(decodeVersion, (value: unknown) =>
    Option.getOrUndefined(Schema.decodeUnknownOption(DeviceAppleState)(value)),
  );
  const decodeAccounts = memoizeByVersion(decodeVersion, (value: unknown) =>
    Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Array(DeviceLocalAccount))(value)),
  );
  const decodeActions = memoizeByVersion(decodeVersion, (value: unknown) =>
    Option.getOrUndefined(Schema.decodeUnknownOption(DeviceActionNameList)(value)),
  );
  const decodeUpdate = memoizeByVersion(decodeVersion, (value: Schema.Json | undefined) =>
    decodeSoftwareUpdate(value),
  );
  const decodeComplianceInfo = memoizeByVersion(decodeVersion, (value: Schema.Json | undefined) =>
    decodeOsCompliance(value),
  );

  // One decode per response version, not per accessor.
  const row = () => decodeRow(device.data);
  const rowSnapshot = () =>
    decodeSnapshot(
      queryClient.getQueryData(enterpriseKeys.item(params.tenantId, "device", params.deviceId)),
    );
  // useQuery snapshots options untracked. Derive enabling predicates from
  // settled cache snapshots and metadata, never from pending query data.
  const trackedDeviceSnapshot = () => {
    // Track the settled cache timestamp without reading the suspending data resource.
    void device.dataUpdatedAt;

    return rowSnapshot();
  };
  const platform = () => trackedDeviceSnapshot()?.proto;
  const deviceSerial = () => trackedDeviceSnapshot()?.serial ?? undefined;
  const deviceName = () => trackedDeviceSnapshot()?.name;

  // The list payload keeps these nested objects opaque so the shared device
  // schema stays small; the detail page decodes them here.
  const appleState = () => decodeApple(row()?.apple);

  const lostMode = () => appleState()?.lostMode ?? null;

  const lostModeDraft = useDeviceLostMode({
    deviceId: () => row()?.id,
    isPlaceholderData: () => device.isPlaceholderData,
    lostMode,
  });

  const localAccounts = () => decodeAccounts(appleState()?.localAccounts) ?? [];
  const {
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
    reset: resetUsers,
  } = useDeviceUsers(detailScope);

  const {
    appleUsers,
    appleUserMessage,
    appleUserAction,
    bindAppleIdentity,
    unbindAppleIdentity,
    reset: resetAppleUsers,
  } = useAppleUserChannels(detailScope);

  const [tab, setTab] = createSignal<"overview" | "scope">("overview");

  /**
   * Pushing a name is a device command, so the option needs both the command
   * permission and an Apple device that advertises the action.
   */
  const canApplyName = () =>
    row()?.proto === "apple" && supports("set-device-name") && canCommand();

  // Reconcile every view of this device at once. Serial awaits here used to
  // turn one command into a chain of round trips after the UI had already
  // moved on, so the refetches run together and callers do not await them.
  const invalidate = async () => {
    const serial = deviceSerial();

    await Promise.all([
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.item(params.tenantId, "device", params.deviceId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.entitySummary(params.tenantId, "device", params.deviceId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.list(params.tenantId, "device"),
      }),
      queryClient.invalidateQueries({ queryKey: enterpriseKeys.deviceSearch(params.tenantId) }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceHealth(params.tenantId, params.deviceId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceHealthSummary(params.tenantId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceActivity(params.tenantId, params.deviceId),
      }),
      queryClient.invalidateQueries({
        queryKey: ["enterprise", "device-handover-impact", params.tenantId, params.deviceId],
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceEffectivePolicy(params.tenantId, params.deviceId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceApplications(params.tenantId, params.deviceId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.applicationInventory(params.tenantId),
      }),
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.abmDevice(params.tenantId, serial),
      }),
    ]);
  };

  const {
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
    applyNameToDevice,
    save,
    detailsDirty,
  } = useDeviceDetails(detailScope, {
    row,
    rowSnapshot,
    isPlaceholderData: () => device.isPlaceholderData,
    dataUpdatedAt: () => device.dataUpdatedAt,
    canApplyName,
    writable,
    invalidate,
  });

  const {
    lockScreenMessage,
    setLockScreenMessage,
    lockScreenIncludeAssetTag,
    setLockScreenIncludeAssetTag,
    lockScreenSupported,
    lockScreenDirty,
    lockScreenProblem,
    latestLockScreenCommand,
    applyLockScreenMessage,
    clearLockScreenOverride,
  } = useDeviceLockScreen(detailScope, {
    row,
    rowSnapshot,
    isPlaceholderData: () => device.isPlaceholderData,
    dataUpdatedAt: () => device.dataUpdatedAt,
    supports,
    invalidate,
  });

  const unsaved = deps.unsavedChanges.useUnsavedChanges(() => detailsDirty() || usersDirty(), {
    title: "Discard device changes?",
    description: "Device details or linked users have edits that have not been saved.",
  });

  const sync = useDeviceSync(detailScope, invalidate);

  const {
    commands,
    activity,
    activityEvents,
    setCommandLimit,
    commandRows,
    visibleCommands,
    hasOlderCommands,
    commandHistoryTruncated,
    reset: resetActivity,
  } = useDeviceActivity(detailScope);

  createEffect(
    () => params.deviceId,
    () => {
      resetActivity();
      resetCommand();
      resetAbm();
      resetDestructive();
      setTab("overview");
      setEditOpen(false);
      resetScope();
      // The route component is reused across device ids; user selection is
      // device-scoped state and must not leak into the next device.
      resetUsers();
      resetAppleUsers();
    },
  );

  const { health, deliveryBadge } = useDeviceHealth(detailScope, platform);

  const windowsFailures = useDeviceWindowsFailures(detailScope, platform);
  const { effectivePolicy, resolved } = useDeviceEffectivePolicy(detailScope);

  const { applications, restrictedSoftware, patchStatus, appNames, catalogue } =
    useDeviceApplications(detailScope, {
      canReadRestricted: () => can("restricted_software.read"),
      canReadPatch: () => can("applications.read"),
      overview: () => tab() === "overview",
    });

  const queuePatch = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (policyId: string) =>
      enterprise.queuePatchPolicyUpdates(params.tenantId, policyId, {
        deviceIds: [DeviceId.fromParam(params.deviceId!)],
      }),
    onSuccess: async (result) => {
      toast.success("Patch update requested", {
        description:
          result.message ?? "The device receives the update on its next management check-in.",
      });
      await Promise.all([
        queryClient.invalidateQueries({
          queryKey: enterpriseKeys.devicePatchStatus(params.tenantId, params.deviceId),
        }),
        queryClient.invalidateQueries({
          queryKey: enterpriseKeys.patchPolicies(params.tenantId),
        }),
      ]);
    },
  }));

  const vppAssignments = useQuery(() => ({
    ...enterpriseQueries.vppAssignments(params.tenantId),
    enabled: can("management.read"),
  }));
  const releaseDeviceLicence = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (input: { adamId: string }) =>
      enterprise.releaseVppAsset(params.tenantId, input.adamId, {
        devices: [params.deviceId!],
      }),
    onSuccess: () =>
      queryClient.invalidateQueries({
        queryKey: enterpriseKeys.vppAssignments(params.tenantId),
      }),
  }));

  /**
   * Device detail does not include group memberships, but the tenant-scoped
   * device search does (the same data the list's Groups column uses). Resolve
   * this device by serial/name once the Scope tab opens. The API gap is
   * reported to the backend owners so this can become a direct read.
   */
  const {
    groupMemberships,
    membershipState,
    groupDirectory,
    groupDirectoryTotal,
    membershipRows,
    joinableGroups,
    selectedGroupId,
    setSelectedGroupId,
    addToGroup,
    removeFromGroup,
    membershipBusy,
    startAddToGroup,
    startRemoveFromGroup,
    reset: resetScope,
  } = useDeviceScope(detailScope, {
    membershipTerm: () => deviceSerial() ?? deviceName(),
    enabled: () => tab() === "scope" && authoritativeLoaded(),
    directoryEnabled: () => tab() === "scope" && Boolean(params.tenantId),
    writable,
    invalidate,
  });

  const {
    configured: abmConfigured,
    abmDevice,
    adeUrl,
    assignAbm,
    adeProfile,
    reset: resetAbm,
  } = useDeviceAbm(
    detailScope,
    deviceSerial,
    () => platform() === "apple" && Boolean(deviceSerial()),
  );

  const {
    command,
    lockPin,
    manifestUrl,
    setManifestUrl,
    osUpdateAction,
    setOsUpdateAction,
    osUpdateDeadline,
    setOsUpdateDeadline,
    reset: resetCommand,
  } = useDeviceRemoteActions(detailScope, invalidate);

  const {
    recoveryDialogOpen,
    setRecoveryDialogOpen,
    recoveryKey,
    recoveryCopied,
    localAdminOpen,
    setLocalAdminOpen,
    localAdminPassword,
    revealRecoveryKey,
    revealLocalAdmin,
    openRecoveryDialog,
    closeRecoveryDialog,
    openLocalAdminDialog,
    closeLocalAdminDialog,
    copyRecoveryKey,
  } = useDeviceRecovery(detailScope);

  // Destructive actions close the confirm dialog only after success; on error
  // the dialog stays open so its `ErrorText` is visible.
  const {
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
    reset: resetDestructive,
  } = useDeviceDestructiveActions(detailScope, {
    row,
    writable,
    canHandover,
    invalidate,
    navigate,
    secretSummary: deviceHandoverSecretSummary,
  });

  /** macOS update status carried on the device row; `undefined` on other platforms. */
  const osUpdate = () => decodeUpdate(row()?.osUpdate);

  const osCompliance = () => decodeComplianceInfo(row()?.osCompliance);

  /**
   * DDM software-update state for iOS/iPadOS.
   *
   * Apple reports `softwareupdate.install-state` and the pending version, not
   * a release feed. macOS keeps the richer SOFA status above, so this only
   * covers the phone/tablet families.
   */
  const ddmUpdate = () => {
    const device = row();

    if (!device || device.proto !== "apple") return undefined;

    if (!/ios|ipados/i.test(device.osEdition ?? "")) return undefined;

    const pending = device.osUpdatePendingVersion?.trim() || null;
    const installState = device.osUpdateInstallState?.trim() || null;
    const failureCount = device.osUpdateFailureCount ?? 0;
    const failed = installState === "failed" || failureCount > 0;

    if (!pending && !installState && !failed) return undefined;

    return { pending, installState, failureCount, failed };
  };

  /** Only a missing security release or a major upgrade is worth a banner. */
  const osUpdateWarning = () => {
    const info = osUpdate();

    return info &&
      (info.status === "security_update_required" || info.status === "update_available")
      ? info
      : undefined;
  };

  /**
   * The plain-English inventory table from the legacy device page. A row is
   * only present when Mattrax actually has the value: empty rows made the old
   * table look broken, so unknown facts are omitted instead of printed.
   */
  const overviewRows = () => {
    const device = row();

    if (!device) return [];

    const warranty = appleWarrantyUrl(device.proto, device.serial);

    return [
      { label: "Management name", value: device.name },
      {
        label: "Device name",
        value: device.physicalName ? (
          <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span>{device.physicalName}</span>
            <Show when={device.nameDrift}>
              <Chip tone="warning">Name drift</Chip>
              <Show when={canCommand() && supports("set-device-name")}>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={applyNameToDevice.isPending}
                  onClick={() => applyNameToDevice.mutate(device.name)}
                >
                  {applyNameToDevice.isPending ? "Queueing…" : "Apply to device"}
                </Button>
              </Show>
            </Show>
          </span>
        ) : undefined,
      },
      {
        label: "Name applied",
        value: device.appliedName ? (
          <>
            {device.appliedName} ·{" "}
            <TimeHoverCard
              label="Name applied"
              value={device.appliedNameAt}
              display="local"
              class="inline w-auto"
            />
          </>
        ) : undefined,
      },
      { label: "Device vendor", value: device.vendor },
      { label: "Model name", value: device.model },
      { label: "Asset tag", value: device.assetTag },
      {
        label: "Serial number",
        value: device.serial ? (
          <span class="inline-flex flex-wrap items-baseline gap-x-2 gap-y-1">
            <span class="font-mono text-xs">{device.serial}</span>
            <Show when={warranty}>
              {(href) => (
                <>
                  <span class="text-muted-foreground" aria-hidden="true">
                    ·
                  </span>
                  <a
                    href={href()}
                    target="_blank"
                    rel="noopener noreferrer"
                    class="font-medium text-brand underline decoration-brand/30 underline-offset-2 hover:decoration-brand"
                  >
                    Check Warranty Coverage
                  </a>
                </>
              )}
            </Show>
          </span>
        ) : undefined,
      },
      { label: "Operating system", value: device.osEdition },
      { label: "Version", value: device.osVersion },
      { label: "Build", value: device.osBuild },
      {
        label: "OS updates",
        value: (() => {
          const info = decodeSoftwareUpdate(device.osUpdate);

          if (isMacOsUpdateTracked(info))
            return (
              <span class="flex flex-col items-start gap-1">
                <SoftwareUpdateTag info={info} />
                <span class="text-xs text-muted-foreground">{softwareUpdateReason(info!)}</span>
              </span>
            );

          const ddm = ddmUpdate();

          if (!ddm) return undefined;

          return (
            <span class="flex flex-col items-start gap-1">
              <Badge variant={ddm.failed ? "warning" : "info"}>
                {ddm.failed
                  ? "Update failed"
                  : ddm.pending
                    ? `${ddm.pending} pending`
                    : "Update pending"}
              </Badge>
              <span class="text-xs text-muted-foreground">
                {ddm.failed
                  ? ddm.failureCount > 1
                    ? `Apple reports the last update failed ${ddm.failureCount} times.`
                    : "Apple reports the last update failed."
                  : ddm.installState
                    ? `State: ${ddm.installState}.`
                    : "Apple reports this update as pending install."}
              </span>
            </span>
          );
        })(),
      },
      { label: "Disk size", value: device.diskTotal },
      { label: "Disk used", value: device.diskUsed },
      {
        label: "Full disk encryption",
        value: diskEncryptionLabel(),
      },
      {
        label: "Windows activation",
        value:
          row()?.proto === "win" ? (
            <span class="flex flex-col items-start gap-1">
              <Chip tone={activationTone()}>{activationStatusLabel() ?? "Not reported"}</Chip>
              <Show when={activationDetail()}>
                {(detail) => (
                  <span
                    class="text-xs text-muted-foreground"
                    title="Installed edition, licence channel and sample time reported by mattraxd"
                  >
                    {detail()}
                  </span>
                )}
              </Show>
            </span>
          ) : undefined,
      },
      {
        label: "Activation lock",
        value: activationLockLabel(),
      },
      {
        label: "Last seen",
        value: device.lastSeenAt ? (
          <span class="inline-flex items-center gap-1.5">
            <PresenceDot online={devicePresence(device, presenceNow()).online} />
            <TimeHoverCard label="Last seen" value={device.lastSeenAt} class="inline w-auto" />
            <span class="text-muted-foreground">
              {devicePresence(device, presenceNow()).online ? "· online" : "· offline"}
            </span>
          </span>
        ) : undefined,
      },
      {
        label: "Enrolled",
        value: device.enrolledAt ? (
          <TimeHoverCard label="Enrolled" value={device.enrolledAt} class="w-auto" />
        ) : undefined,
      },
    ].filter((entry) => entry.value !== undefined && entry.value !== null && entry.value !== "");
  };

  const fileVaultLabel = () => {
    const status = row()?.fileVaultStatus;

    if (status === "enabled") return "Enabled";

    if (status === "disabled") return "Disabled";

    if (status === "unknown") return "Unknown";
    const value = row()?.fileVaultEnabled;

    if (value === null || value === undefined) return "Not reported";

    return value ? "Enabled" : "Disabled";
  };

  /** FileVault on Apple, BitLocker on Windows; Android does not report either. */
  const diskEncryptionLabel = () => {
    const device = row();

    if (!device) return undefined;

    if (device.fileVaultStatus != null || device.fileVaultEnabled != null) return fileVaultLabel();

    const bitLocker = device.windows?.security.bitLockerEnabled;

    if (bitLocker === null || bitLocker === undefined) return undefined;

    return bitLocker ? "BitLocker enabled" : "BitLocker disabled";
  };

  /**
   * Activation is reported by mattraxd's WMI sample, never by the
   * OMA-DM inventory. Other platforms have no activation state at all.
   */
  const windowsActivation = () => row()?.windows?.security.activation;

  const activationStatusLabel = () => {
    const activation = windowsActivation();

    if (!activation) return null;

    if (activation.status === "activated") return "Activated";

    if (activation.status === "not-activated") return "Not activated";

    return "Unknown";
  };

  const activationTone = (): ChipTone => {
    const status = windowsActivation()?.status;

    if (status === "activated") return "success";

    if (status === "not-activated") return "warning";

    return "muted";
  };

  /**
   * Supporting detail for the single activation row: the installed edition
   * (`Win32_OperatingSystem.Caption`), licence channel and sample age. The raw
   * `LicenseStatus` stays in the API for support rather than being shown as an
   * unexplained integer.
   */
  const activationDetail = () => {
    const activation = windowsActivation();

    if (!activation) return null;

    const details = [activation.edition, activation.productKeyChannel]
      .filter((part): part is string => Boolean(part))
      .join(" · ");

    if (!details && !activation.updatedAt) return null;

    return (
      <>
        {details}
        <Show when={activation.updatedAt}>
          {(updatedAt) => (
            <>
              {details ? " · " : ""}updated{" "}
              <TimeHoverCard label="Activation sampled" value={updatedAt()} class="inline w-auto" />
            </>
          )}
        </Show>
      </>
    );
  };

  /**
   * Only render Activation Lock when the device actually reported it. A bypass
   * code is the strongest signal; `isActivationLockManageable` distinguishes a
   * supervised device Mattrax can clear from one it cannot.
   */
  const activationLockLabel = () => {
    const device = row();

    if (!device) return undefined;

    if (device.activationLockBypassCodeEscrowed) return "Bypass code escrowed";

    if (device.isActivationLockManageable === true) return "Manageable";

    if (device.isActivationLockManageable === false) return "Not manageable";

    return undefined;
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

  /**
   * Provisioning mode Google actually gave the device. `DEVICE_OWNER` is a
   * fully managed (company-owned) device; `PROFILE_OWNER` is a work profile on
   * a device that may be personally owned.
   */
  const androidManagementModeLabel = (value: string | null | undefined) => {
    switch (value) {
      case "DEVICE_OWNER":
        return "Fully managed";
      case "PROFILE_OWNER":
        return "Work profile";
      default:
        return "Not reported";
    }
  };

  const androidOwnershipLabel = (value: string | null | undefined) => {
    switch (value) {
      case "COMPANY_OWNED":
        return "Company owned";
      case "PERSONALLY_OWNED":
        return "Personally owned";
      default:
        return "Not reported";
    }
  };

  /** Human label for the raw AMAPI enum values stored on Android devices. */
  const androidLabel = (value: string | null | undefined) => {
    if (!value) return "Not reported";

    if (value === "MANAGEMENT_MODE_UNSPECIFIED" || value === "OWNERSHIP_UNSPECIFIED")
      return "Not reported";

    return value
      .toLowerCase()
      .split("_")
      .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
      .join(" ");
  };

  const capabilityLabels = () => {
    const value = row()?.capabilities;

    if (value == null) return [];

    if (Array.isArray(value)) return value.map(String);

    if (isString(value)) return [value];

    return [JSON.stringify(value)];
  };

  return (
    <Page wide>
      {unsaved.prompt}
      <Show
        when={row()}
        fallback={
          <Show when={device.isError} fallback={<PageSkeleton rows={8} />}>
            <Card>
              <CardContent>
                <div class="flex flex-col items-start gap-3">
                  <div class="min-w-0">
                    <p class="text-xs font-medium text-foreground">
                      This device could not be loaded
                    </p>
                    <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                      It may have been deleted, or you may not have access to it.
                    </p>
                  </div>
                  <ErrorText error={device.error} />
                  <div class="flex flex-wrap items-center gap-2">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={device.isFetching}
                      onClick={() => void device.refetch()}
                    >
                      {device.isFetching ? "Retrying…" : "Try again"}
                    </Button>
                    <Button
                      as="a"
                      size="sm"
                      variant="outline"
                      href={`/t/${params.tenantId}/devices`}
                    >
                      Back to devices
                    </Button>
                  </div>
                </div>
              </CardContent>
            </Card>
          </Show>
        }
      >
        <>
          <section class="relative overflow-hidden rounded-xl border border-border bg-card shadow-card">
            <div class="relative flex flex-col gap-4 p-4 sm:p-5 lg:flex-row lg:items-start lg:justify-between">
              <div class="flex min-w-0 items-start gap-4 sm:gap-5">
                <DeviceArtwork proto={row()!.proto} modelIdentifier={row()!.modelIdentifier} />
                <div class="min-w-0 pt-0.5">
                  <PageBreadcrumbs title={row()!.name} />
                  <h1 class="truncate text-xl font-semibold leading-tight tracking-tight text-foreground sm:text-2xl">
                    {row()!.name}
                  </h1>
                  <Show when={row()!.model}>
                    {(model) => (
                      <p class="mt-1 truncate text-xs leading-5 text-muted-foreground">{model()}</p>
                    )}
                  </Show>
                  <div class="mt-3 flex flex-wrap items-center gap-1.5">
                    <DeviceStatusTag status={row()!.status} />
                    <DevicePresenceBadge
                      status={row()!.status}
                      lastSeenAt={row()!.lastSeenAt}
                      now={presenceNow()}
                    />
                    <PlatformBadge proto={row()!.proto} />
                    <Show when={row()!.awaitingConfiguration}>
                      <Badge variant="warning">Awaiting setup</Badge>
                    </Show>
                    <DeviceHealthTag level={settledQueryData(health)?.health.level ?? "unknown"} />
                    <Show when={isMacOsUpdateTracked(osUpdate())}>
                      <SoftwareUpdateTag info={osUpdate()} />
                    </Show>
                    <Show when={osCompliance()}>
                      {(compliance) => <OsComplianceTag info={compliance()} />}
                    </Show>
                    <Show when={ddmUpdate()}>
                      {(ddm) => (
                        <Badge variant={ddm().failed ? "warning" : "info"}>
                          {ddm().failed
                            ? "Update failed"
                            : ddm().pending
                              ? `${ddm().pending} pending`
                              : "Update pending"}
                        </Badge>
                      )}
                    </Show>
                  </div>
                </div>
              </div>
              <div class="flex flex-wrap items-center gap-2 lg:justify-end">
                <Show when={writable()}>
                  <Button
                    variant="outline"
                    size="icon-sm"
                    aria-label="Edit device details"
                    title="Edit details"
                    onClick={() => setEditOpen(true)}
                  >
                    <SettingsIcon class="size-3.5" />
                  </Button>
                </Show>
                <Show when={canHandover()}>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => setHandoverOpen(true)}
                    title="Export escrowed secrets in a sealed archive before the device leaves management"
                  >
                    Hand over
                  </Button>
                </Show>
                <Show when={canCommand() && supports("sync")}>
                  <Button
                    variant="outline"
                    size="icon-sm"
                    aria-label="Sync device now"
                    title="Sync device now"
                    onClick={() => sync.mutate()}
                    disabled={sync.isPending || row()!.status !== "enrolled"}
                  >
                    <span
                      class={sync.isPending ? "animate-spin motion-reduce:animate-none" : undefined}
                    >
                      <RefreshCw class="size-3.5" />
                    </span>
                  </Button>
                </Show>
                <Show when={writable()}>
                  <Show
                    when={row()!.status === "enrolled"}
                    fallback={
                      <Button
                        variant="destructive"
                        size="sm"
                        onClick={() => setConfirmAction("delete")}
                        disabled={remove.isPending}
                      >
                        Delete
                      </Button>
                    }
                  >
                    <Button
                      variant="destructive"
                      size="sm"
                      onClick={() => setConfirmAction("unenroll")}
                      disabled={unenroll.isPending}
                    >
                      Unenroll
                    </Button>
                  </Show>
                </Show>
              </div>
            </div>
          </section>
          <Show when={osUpdateWarning()}>
            {(info) => (
              <div
                role="status"
                class="flex items-start gap-2.5 rounded-xl border border-warning/25 bg-warning/[0.06] px-3.5 py-3 text-xs leading-relaxed text-warning-foreground"
              >
                <CircleAlert class="mt-0.5 size-4 shrink-0" aria-hidden="true" />
                <div class="min-w-0 flex-1">
                  <p class="font-medium">
                    {info().status === "security_update_required"
                      ? "Security update required"
                      : "macOS update available"}
                  </p>
                  <p class="mt-0.5 text-muted-foreground">
                    {softwareUpdateReason(info())}
                    <Show when={info().latestVersion}>
                      {" "}
                      The latest release is macOS {info().latestVersion}
                      <Show when={info().releaseDate}>
                        {" ("}
                        <TimeHoverCard
                          label="Release date"
                          value={info().releaseDate}
                          display="local"
                          class="inline w-auto"
                        />
                        {")"}
                      </Show>
                      .
                    </Show>
                  </p>
                  <Show when={info().securityInfoUrl}>
                    {(href) => (
                      <a
                        href={href()}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="mt-2 inline-flex text-xs font-medium text-brand underline decoration-brand/30 underline-offset-2 hover:decoration-brand"
                      >
                        Security details
                      </a>
                    )}
                  </Show>
                </div>
              </div>
            )}
          </Show>
          <Tabs
            value={tab()}
            onValueChange={(value) => {
              if (value === "overview" || value === "scope") setTab(value);
            }}
            class="flex flex-col"
          >
            <TabsList aria-label="Device sections" class="self-start">
              <TabsTab value="overview">Overview</TabsTab>
              <TabsTab value="scope">Scope</TabsTab>
            </TabsList>

            <TabsPanel value="overview">
              <div
                class="grid items-start gap-4 lg:grid-cols-(--overview-grid)"
                style={{ "--overview-grid": "minmax(0,1fr) minmax(0,360px)" }}
              >
                <div class="min-w-0 space-y-4">
                  <DetailCard
                    flush
                    title="Overview"
                    description="Identity, hardware and management facts reported by the device."
                  >
                    <table class="w-full text-xs">
                      <caption class="sr-only">Device inventory</caption>
                      <tbody class="divide-y divide-border">
                        <For each={overviewRows()}>
                          {(entry) => (
                            <tr>
                              <th
                                scope="row"
                                class="w-2/5 px-4 py-2.5 text-left align-top text-xs font-medium text-muted-foreground sm:w-52"
                              >
                                {entry.label}
                              </th>
                              <td class="px-4 py-2.5 align-top break-words text-foreground">
                                {entry.value}
                              </td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </DetailCard>
                  <DeviceAttributesPanel
                    tenantId={params.tenantId ?? ""}
                    deviceId={row()?.id ?? ""}
                    proto={row()?.proto ?? "apple"}
                    values={row()?.attributes}
                    writable={writable()}
                    collectAllowed={can("scripts.write")}
                  />
                  <DetailCard
                    title="Security & inventory"
                    description="Key escrow, capabilities and the last inventory snapshot."
                    action={
                      <Show
                        when={
                          canCommand() && row()!.proto === "apple" && row()!.status === "enrolled"
                        }
                      >
                        <Button
                          variant="outline"
                          size="sm"
                          disabled={command.isPending}
                          onClick={() => command.mutate({ action: "collect-security-info" })}
                        >
                          Collect security info
                        </Button>
                      </Show>
                    }
                  >
                    <div class="space-y-4">
                      <dl class="grid gap-x-6 sm:grid-cols-2">
                        <MetaRow label="FileVault recovery key">
                          <span class="flex flex-wrap items-center justify-end gap-2">
                            <Chip tone={row()!.recoveryKeyEscrowed ? "success" : "warning"}>
                              {row()!.recoveryKeyEscrowed ? "Escrowed" : "Not escrowed"}
                            </Chip>
                            <Show when={row()!.recoveryKeyEscrowed && canRevealKey()}>
                              <Button variant="outline" size="xs" onClick={openRecoveryDialog}>
                                Reveal
                              </Button>
                            </Show>
                          </span>
                        </MetaRow>
                        <MetaRow label="Bootstrap token">
                          <Chip tone={row()!.bootstrapTokenEscrowed ? "success" : "warning"}>
                            {row()!.bootstrapTokenEscrowed ? "Escrowed" : "Not escrowed"}
                          </Chip>
                        </MetaRow>
                        <MetaRow label="Local administrator">
                          <span class="flex flex-wrap items-center justify-end gap-2">
                            <Chip tone={row()!.localAdminPasswordEscrowed ? "success" : "warning"}>
                              {row()!.localAdminPasswordEscrowed ? "Escrowed" : "Not created"}
                            </Chip>
                            <Show when={row()!.localAdminPasswordEscrowed && canRevealKey()}>
                              <Button
                                variant="outline"
                                size="xs"
                                onClick={() => {
                                  openLocalAdminDialog();
                                }}
                              >
                                Reveal
                              </Button>
                            </Show>
                          </span>
                        </MetaRow>
                        <MetaRow label="Recovery key updated">
                          <TimeHoverCard
                            label="Recovery key updated"
                            value={row()!.recoveryKeyUpdatedAt}
                            display="local"
                            class="w-auto"
                          />
                        </MetaRow>
                        <MetaRow label="Battery health">
                          {row()!.batteryHealth ?? "Not reported"}
                        </MetaRow>
                        <MetaRow label="Model identifier">
                          {row()!.modelIdentifier ?? "Not reported"}
                        </MetaRow>
                        <MetaRow label="Model number">
                          {row()!.modelNumber ?? "Not reported"}
                        </MetaRow>
                        <MetaRow label="Inventory updated">
                          <TimeHoverCard
                            label="Inventory updated"
                            value={row()!.inventoryUpdatedAt}
                            display="local"
                            class="w-auto"
                          />
                        </MetaRow>
                      </dl>
                      <Show when={row()!.awaitingConfiguration}>
                        <p class="rounded-lg bg-warning/[0.07] p-3 text-xs text-warning">
                          <strong class="font-medium">Setup is not complete.</strong> The device is
                          held at the Remote Management pane until its local administrator and
                          declarations are applied. Mattrax sends <code>DeviceConfigured</code>{" "}
                          automatically once the declaration report is valid.
                        </p>
                      </Show>
                      <Show when={row()!.proto === "apple" && !row()!.recoveryKeyEscrowed}>
                        <p class="rounded-lg bg-warning/[0.07] p-3 text-xs text-warning">
                          <strong class="font-medium">
                            No FileVault recovery key is escrowed.
                          </strong>{" "}
                          If FileVault is enabled and the Mac is lost, the disk cannot be unlocked
                          with a Mattrax-held key. Collect security info after FileVault has been
                          enabled on the device.
                        </p>
                      </Show>
                      <Show when={row()!.proto === "apple" && !row()!.bootstrapTokenEscrowed}>
                        <p class="rounded-lg bg-warning/[0.07] p-3 text-xs text-warning">
                          <strong class="font-medium">No bootstrap token is escrowed.</strong>{" "}
                          Secure-token operations such as granting a user a Secure Token or
                          authorising some software updates may prompt for an administrator.
                        </p>
                      </Show>
                      <div>
                        <p class="label-caps flex flex-wrap items-center gap-2">
                          Client capabilities
                        </p>
                        <Show
                          when={capabilityLabels().length > 0}
                          fallback={
                            <p class="mt-1 text-xs text-muted-foreground">
                              No capabilities have been reported yet.
                            </p>
                          }
                        >
                          <div class="mt-2 flex max-h-40 flex-wrap gap-1.5 overflow-auto">
                            <For each={capabilityLabels()}>
                              {(capability) => (
                                <span class="rounded-full border border-border bg-surface px-2 py-0.5 text-xs text-muted-foreground">
                                  {capability}
                                </span>
                              )}
                            </For>
                          </div>
                        </Show>
                      </div>
                      <Show when={!row()!.inventoryUpdatedAt}>
                        <p class="text-xs text-muted-foreground">
                          Security and inventory values are filled in the next time the device
                          reports its DDM status items.
                        </p>
                      </Show>
                      <ErrorText error={command.error} />
                    </div>
                  </DetailCard>
                  <Show when={row()!.proto === "win"}>
                    <DetailCard
                      flush
                      title="Enrollment & management failures"
                      description="Newest Windows faults recorded for this device, kept for 30 days."
                    >
                      <Show
                        when={platform() === "win" && settledQueryData(windowsFailures)}
                        fallback={
                          <div class="p-4 sm:p-5">
                            <Show
                              when={windowsFailures.isError}
                              fallback={<SkeletonRows rows={3} />}
                            >
                              <QueryError
                                error={windowsFailures.error}
                                onRetry={() => void windowsFailures.refetch()}
                              />
                            </Show>
                          </div>
                        }
                      >
                        {(failures) => (
                          <Show
                            when={failures().failures.length > 0}
                            fallback={
                              <p class="px-4 py-6 text-xs text-muted-foreground sm:px-5">
                                No failures recorded.
                              </p>
                            }
                          >
                            <ul class="divide-y divide-border">
                              <For each={failures().failures}>
                                {(failure) => (
                                  <li class="px-4 py-2.5 text-xs sm:px-5">
                                    <div class="flex items-center justify-between gap-2">
                                      <span class="flex min-w-0 items-center gap-1.5">
                                        <Chip tone={windowsFailureTone(failure.phase)}>
                                          <span class="uppercase tracking-wide">
                                            {failure.phase}
                                          </span>
                                        </Chip>
                                        <strong
                                          class="min-w-0 truncate font-medium text-foreground"
                                          title={failure.message}
                                        >
                                          {failure.message}
                                        </strong>
                                      </span>
                                      <TimeHoverCard
                                        label="Failure"
                                        value={failure.at}
                                        focusable={false}
                                        class="w-auto shrink-0 whitespace-nowrap text-xs text-muted-foreground"
                                      />
                                    </div>
                                    <Show when={failure.code || failure.detail}>
                                      <p class="mt-1 break-all text-muted-foreground">
                                        {[failure.code, failure.detail].filter(Boolean).join(" · ")}
                                      </p>
                                    </Show>
                                  </li>
                                )}
                              </For>
                            </ul>
                          </Show>
                        )}
                      </Show>
                    </DetailCard>
                  </Show>
                  <Show when={row()!.proto === "win"}>
                    <WindowsSecurityCard
                      tenantId={params.tenantId}
                      deviceId={params.deviceId}
                      canCommand={canCommand()}
                      canReveal={canRevealKey()}
                    />
                  </Show>
                  <Show when={catalogue().length > 0}>
                    <DetailCard
                      flush
                      title="Catalogue apps"
                      description="Managed by the software catalogue: installed version, target release and the last install attempt."
                    >
                      <ul class="max-h-80 divide-y divide-border overflow-auto">
                        <For each={catalogue()}>
                          {(state) => (
                            <li class="space-y-1 px-4 py-2.5 text-xs sm:px-5">
                              <div class="flex flex-wrap items-center justify-between gap-2">
                                <span class="min-w-0 flex-1">
                                  <span class="block truncate font-medium text-foreground">
                                    {state.applicationName}
                                  </span>
                                  <span class="block truncate font-mono text-xs text-muted-foreground">
                                    {state.titleId ?? state.bundleId}
                                  </span>
                                </span>
                                <span class="flex shrink-0 items-center gap-1.5">
                                  <Chip
                                    tone={
                                      state.state === "current"
                                        ? "success"
                                        : state.state === "unknown"
                                          ? "muted"
                                          : "warning"
                                    }
                                  >
                                    {state.state === "current"
                                      ? "Current"
                                      : state.state === "behind"
                                        ? "Behind"
                                        : state.state === "updating"
                                          ? "Updating"
                                          : state.state === "failed"
                                            ? "Failed"
                                            : "Unknown"}
                                  </Chip>
                                </span>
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
                                  <Show when={state.lastAttemptStatus}>
                                    {" · "}
                                    {state.lastAttemptStatus}
                                  </Show>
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
                    </DetailCard>
                  </Show>
                  <Show when={row()!.proto === "apple"}>
                    <DetailCard
                      title="Apple Watch"
                      description={
                        isAppleWatchDevice(row()!)
                          ? "This device is an Apple Watch paired through an iPhone. Apple does not support standalone watch management or watch app installs."
                          : "Watches pair through a supervised iPhone and then appear here with their own inventory and compliance state."
                      }
                    >
                      <div class="space-y-3 p-4">
                        <p class="text-xs leading-relaxed text-muted-foreground">
                          {APPLE_WATCH_MANAGEMENT_LIMITATIONS}
                        </p>
                        <Show when={(row()!.pairedWatches ?? []).length > 0}>
                          <ul class="divide-y divide-border rounded-lg border border-border">
                            <For each={row()!.pairedWatches ?? []}>
                              {(watch) => (
                                <li class="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2">
                                  <a
                                    href={routes.tenant(params.tenantId).device(watch.id)}
                                    class="min-w-0 flex-1 truncate text-xs font-medium text-foreground hover:underline"
                                  >
                                    {watch.name}
                                  </a>
                                  <span class="text-xs text-muted-foreground">
                                    {watch.model ?? "Apple Watch"}
                                  </span>
                                  <span class="text-xs text-muted-foreground">
                                    watchOS {watch.osVersion ?? "unknown"}
                                  </span>
                                  <Badge variant="outline">{watch.status}</Badge>
                                  <span class="text-xs text-muted-foreground">
                                    Last seen{" "}
                                    <TimeHoverCard
                                      label="Last seen"
                                      value={watch.lastSeenAt}
                                      display="local"
                                      class="inline w-auto"
                                    />
                                  </span>
                                </li>
                              )}
                            </For>
                          </ul>
                        </Show>
                        <Show when={row()!.pairedPhone}>
                          {(phone) => (
                            <p class="text-xs text-muted-foreground">
                              Paired with{" "}
                              <a
                                class="font-medium text-foreground hover:underline"
                                href={routes.tenant(params.tenantId).device(phone().id)}
                              >
                                {phone().name}
                              </a>
                              {phone().serial ? ` (${phone().serial})` : ""}.
                            </p>
                          )}
                        </Show>
                        <Show
                          when={
                            isAppleWatchDevice(row()!) &&
                            (row()!.pairedWatches ?? []).length === 0 &&
                            !row()!.pairedPhone
                          }
                        >
                          <p class="text-xs leading-relaxed text-warning-foreground">
                            No paired iPhone is recorded for this watch. It enrolled without the
                            Apple Watch pairing token, so Mattrax cannot confirm which iPhone owns
                            it. Start pairing again from the supervised iPhone so the relationship
                            is verified.
                          </p>
                        </Show>
                        <Show
                          when={
                            !isAppleWatchDevice(row()!) && (row()!.pairedWatches ?? []).length === 0
                          }
                        >
                          <p class="text-xs leading-relaxed text-muted-foreground">
                            No paired watch has reported through this iPhone yet. Apple sends a
                            watch to Mattrax only after it enrols with a pairing token from this
                            phone.
                          </p>
                        </Show>
                      </div>
                    </DetailCard>
                  </Show>
                  <Show
                    when={
                      row()!.proto === "apple" &&
                      (vppAssignments.data?.assignments ?? []).some(
                        (assignment) => assignment.deviceId === params.deviceId,
                      )
                    }
                  >
                    <DetailCard
                      flush
                      title="Apps & Books licences"
                      description="VPP seats consumed by this device. Releasing one returns it to the tenant pool; it does not uninstall the app."
                    >
                      <ul class="divide-y divide-border">
                        <For
                          each={(vppAssignments.data?.assignments ?? []).filter(
                            (assignment) => assignment.deviceId === params.deviceId,
                          )}
                        >
                          {(assignment) => (
                            <li class="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5">
                              <span class="min-w-0 flex-1 truncate font-mono text-xs text-foreground">
                                {assignment.adamId}
                              </span>
                              <Badge variant="outline">{assignment.state}</Badge>
                              <span class="text-xs text-muted-foreground">
                                Updated{" "}
                                <TimeHoverCard
                                  label="Licence updated"
                                  value={assignment.updatedAt}
                                  display="local"
                                  class="inline w-auto"
                                />
                              </span>
                              <Show
                                when={can("management.write") && assignment.state === "assigned"}
                              >
                                <Button
                                  variant="ghost"
                                  size="sm"
                                  disabled={releaseDeviceLicence.isPending}
                                  onClick={() =>
                                    releaseDeviceLicence.mutate({ adamId: assignment.adamId })
                                  }
                                >
                                  Release
                                </Button>
                              </Show>
                            </li>
                          )}
                        </For>
                      </ul>
                      <div class="px-4 py-2">
                        <ErrorText error={releaseDeviceLicence.error} />
                      </div>
                    </DetailCard>
                  </Show>
                  <DetailCard
                    flush
                    title="Applications"
                    description={
                      appNames().length > 0 ? (
                        <>
                          {appNames().length} reported · updated{" "}
                          <TimeHoverCard
                            label="Applications updated"
                            value={row()!.applicationsUpdatedAt}
                            display="local"
                            class="inline w-auto"
                          />
                        </>
                      ) : (
                        "Installed applications reported by the device."
                      )
                    }
                    action={
                      <span class="flex flex-wrap items-center justify-end gap-2">
                        <Show when={row()!.applicationsStale}>
                          <Chip tone="warning">
                            {row()!.applicationsUpdatedAt ? "Stale" : "Never reported"}
                          </Chip>
                        </Show>
                        <Show
                          when={
                            canCommand() && row()!.proto === "apple" && row()!.status === "enrolled"
                          }
                        >
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={command.isPending}
                            onClick={() => command.mutate({ action: "refresh-applications" })}
                          >
                            Refresh applications
                          </Button>
                        </Show>
                      </span>
                    }
                  >
                    <Show
                      when={settledQueryData(applications)}
                      fallback={
                        <div class="p-4 sm:p-5">
                          <Show when={applications.isError} fallback={<SkeletonRows rows={4} />}>
                            <QueryError
                              error={applications.error}
                              onRetry={() => void applications.refetch()}
                            />
                          </Show>
                        </div>
                      }
                    >
                      <Show
                        when={appNames().length > 0}
                        fallback={
                          <p class="px-4 py-6 text-xs text-muted-foreground sm:px-5">
                            No installed applications have been reported yet. Apple devices are
                            refreshed daily; Android devices report on every status notification and
                            Windows devices daily.
                          </p>
                        }
                      >
                        <ul class="max-h-96 divide-y divide-border overflow-auto">
                          <For each={appNames()}>
                            {(application) => (
                              <li class="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 text-xs sm:px-5">
                                <span class="min-w-0 flex-1">
                                  <span class="block truncate font-medium text-foreground">
                                    {application.name ?? application.bundleId}
                                  </span>
                                  <span class="block truncate font-mono text-xs text-muted-foreground">
                                    {application.bundleId}
                                    <Show when={application.publisher}>
                                      {" · "}
                                      {application.publisher}
                                    </Show>
                                  </span>
                                </span>
                                <span class="flex shrink-0 flex-wrap items-center justify-end gap-1.5 text-xs">
                                  <span class="tabular-nums text-muted-foreground">
                                    {application.version ?? application.shortVersion ?? "—"}
                                  </span>
                                  <span class="tabular-nums text-muted-foreground">
                                    {formatBytes(application.bundleSize)}
                                  </span>
                                  <Show when={application.isManaged}>
                                    <Chip tone="brand">Managed</Chip>
                                  </Show>
                                  <Show when={application.hasUpdateAvailable}>
                                    <Chip tone="warning">Update available</Chip>
                                  </Show>
                                </span>
                              </li>
                            )}
                          </For>
                        </ul>
                      </Show>
                    </Show>
                  </DetailCard>
                  <Show
                    when={
                      (settledQueryData(patchStatus)?.policies.length ?? 0) > 0 &&
                      can("applications.read")
                    }
                  >
                    <DetailCard
                      flush
                      title="Patch management"
                      description="Third-party patch policies that apply to this device, with the installed and target versions."
                    >
                      <ul class="divide-y divide-border">
                        <For each={settledQueryData(patchStatus)!.policies}>
                          {(patch) => (
                            <li class="flex flex-wrap items-center justify-between gap-2 px-4 py-3 text-xs sm:px-5">
                              <span class="min-w-0 flex-1">
                                <a
                                  href={routes.tenant(params.tenantId).patchPolicy(patch.policyId)}
                                  class="block truncate font-medium text-foreground hover:underline"
                                >
                                  {patch.applicationName}
                                </a>
                                <span class="mt-0.5 block text-xs text-muted-foreground">
                                  {patch.policyName} · installed{" "}
                                  {patch.reportedVersion ?? "unknown"} · target{" "}
                                  {patch.targetVersion ?? "newest installer"}
                                </span>
                                <Show when={patch.updateStatus}>
                                  <span class="mt-0.5 block text-xs text-muted-foreground">
                                    Last attempt: {patch.updateStatus}
                                    {patch.deadline
                                      ? " · due " + new Date(patch.deadline).toLocaleDateString()
                                      : ""}
                                  </span>
                                </Show>
                              </span>
                              <span class="flex shrink-0 items-center gap-2">
                                <Chip
                                  tone={
                                    patch.state === "current"
                                      ? "success"
                                      : patch.state === "below-minimum"
                                        ? "warning"
                                        : "muted"
                                  }
                                >
                                  {patch.stateLabel}
                                </Chip>
                                <Show when={can("applications.write") && patch.state !== "current"}>
                                  <Button
                                    variant="outline"
                                    size="sm"
                                    disabled={queuePatch.isPending}
                                    onClick={() => queuePatch.mutate(patch.policyId)}
                                  >
                                    Queue update
                                  </Button>
                                </Show>
                              </span>
                            </li>
                          )}
                        </For>
                      </ul>
                    </DetailCard>
                  </Show>
                  <Show
                    when={
                      settledQueryData(restrictedSoftware) &&
                      ((settledQueryData(restrictedSoftware)?.violations.length ?? 0) > 0 ||
                        (settledQueryData(restrictedSoftware)?.rules.length ?? 0) > 0)
                    }
                  >
                    <DetailCard
                      flush
                      title="Restricted software"
                      description="Deny-list matches recorded for this device, and the rules that apply here."
                    >
                      <Show
                        when={settledQueryData(restrictedSoftware)!.violations.length > 0}
                        fallback={
                          <p class="px-4 py-6 text-xs text-muted-foreground sm:px-5">
                            No restricted software has been detected on this device.
                          </p>
                        }
                      >
                        <ul class="divide-y divide-border">
                          <For each={settledQueryData(restrictedSoftware)!.violations}>
                            {(violation) => (
                              <li class="px-4 py-3 text-xs sm:px-5">
                                <div class="flex flex-wrap items-center justify-between gap-2">
                                  <span class="min-w-0">
                                    <a
                                      href={`/t/${params.tenantId}/restricted-software/${violation.ruleId}`}
                                      class="font-medium text-foreground hover:underline"
                                    >
                                      {violation.ruleName}
                                    </a>
                                    <span class="block truncate font-mono text-xs text-muted-foreground">
                                      {violation.matchedBundleId}
                                    </span>
                                  </span>
                                  <span class="flex shrink-0 items-center gap-1.5 text-xs">
                                    <Chip
                                      tone={
                                        violation.enforcementState === "enforced"
                                          ? "success"
                                          : violation.enforcementState === "failed"
                                            ? "danger"
                                            : violation.enforcementState === "pending"
                                              ? "warning"
                                              : "muted"
                                      }
                                    >
                                      {violation.enforcementState === "detection-only"
                                        ? "Detection only"
                                        : violation.enforcementState}
                                    </Chip>
                                    <Chip tone={violation.status === "open" ? "warning" : "muted"}>
                                      {violation.status}
                                    </Chip>
                                  </span>
                                </div>
                                <Show when={violation.enforcementDetail}>
                                  <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                                    {violation.enforcementDetail}
                                  </p>
                                </Show>
                              </li>
                            )}
                          </For>
                        </ul>
                      </Show>
                      <Show when={settledQueryData(restrictedSoftware)!.rules.length > 0}>
                        <div class="border-t border-border px-4 py-3 sm:px-5">
                          <p class="text-xs font-medium uppercase tracking-wide text-muted-foreground">
                            Applicable rules
                          </p>
                          <ul class="mt-2 space-y-1.5">
                            <For each={settledQueryData(restrictedSoftware)!.rules}>
                              {(rule) => (
                                <li class="flex flex-wrap items-center justify-between gap-2 text-xs">
                                  <span class="min-w-0 truncate text-foreground">{rule.name}</span>
                                  <span class="text-xs text-muted-foreground">
                                    {rule.enforcement.label}
                                  </span>
                                </li>
                              )}
                            </For>
                          </ul>
                        </div>
                      </Show>
                    </DetailCard>
                  </Show>
                  <Show when={row()!.android}>
                    {(android) => (
                      <DetailCard
                        title="Android management"
                        description="State reported by the Android Management API."
                      >
                        <dl class="grid gap-x-6 sm:grid-cols-2">
                          <MetaRow label="Management mode">
                            {androidManagementModeLabel(android().managementMode)}
                          </MetaRow>
                          <MetaRow label="Ownership">
                            {androidOwnershipLabel(android().ownership)}
                          </MetaRow>
                          <MetaRow label="Google state">{androidLabel(android().state)}</MetaRow>
                          <MetaRow label="API level">
                            {android().apiLevel === null
                              ? "Not reported"
                              : String(android().apiLevel)}
                          </MetaRow>
                          <MetaRow label="Security patch">
                            {android().securityPatchLevel ?? "Not reported"}
                          </MetaRow>
                          <MetaRow label="Applied policy">
                            <span class="break-all font-mono text-xs">
                              {android().appliedPolicyName ?? "Not reported"}
                            </span>
                          </MetaRow>
                          <MetaRow label="Network operator">
                            {android().networkOperator ?? "Not reported"}
                          </MetaRow>
                          <MetaRow label="Memory">
                            {android().totalRam === null
                              ? "Not reported"
                              : formatBytes(android().totalRam)}
                          </MetaRow>
                          <MetaRow label="Enrollment token">
                            <span class="break-all font-mono text-xs">
                              {android().enrollmentTokenName ?? "Not reported"}
                            </span>
                          </MetaRow>
                        </dl>
                        <Show when={android().disabledReason}>
                          {(reason) => (
                            <p class="mt-3 rounded-lg bg-warning/[0.07] p-3 text-xs text-warning">
                              {reason()}
                            </p>
                          )}
                        </Show>
                      </DetailCard>
                    )}
                  </Show>
                  <Show when={row()!.proto === "apple" && row()!.serial}>
                    {(_serial) => (
                      <Errored
                        fallback={(error, reset) => {
                          // The panel threw while rendering. That says nothing
                          // about the serial's inventory, so report the real
                          // failure with an Error ID instead of sending the
                          // operator to upload a credential and resync.
                          const failure =
                            raisedFailure(error()) ??
                            `Unrecognised render failure: ${String(error())}`;
                          const reference = reportRenderFailure("dashboard", failure);

                          return (
                            <DetailCard
                              title="Apple Business Manager"
                              description="Automated Device Enrollment state for this serial."
                            >
                              <QueryError error={failure} onRetry={reset} />
                              <p class="mt-3 text-xs text-muted-foreground">
                                Error ID{" "}
                                <code class="font-mono text-xs text-foreground">{reference}</code>.{" "}
                                <a
                                  class="font-medium text-foreground underline underline-offset-2"
                                  href={`/t/${params.tenantId}/settings/management/apple`}
                                >
                                  Open Apple Business Manager settings
                                </a>
                                .
                              </p>
                            </DetailCard>
                          );
                        }}
                      >
                        <AbmPanel
                          tenantId={params.tenantId}
                          writable={can("management.write")}
                          configured={abmConfigured()}
                          device={settledQueryData(abmDevice)}
                          deviceIsError={abmDevice.isError}
                          deviceError={abmDevice.error}
                          onRetryDevice={() => void abmDevice.refetch()}
                          assignPending={assignAbm.isPending}
                          assignError={assignAbm.error}
                          onAssign={() => assignAbm.mutate()}
                          profilePending={adeProfile.isPending}
                          profileError={adeProfile.error}
                          onCreateProfile={() => adeProfile.mutate()}
                          adeUrl={adeUrl()}
                        />
                      </Errored>
                    )}
                  </Show>
                  <Show when={row()!.autopilot}>
                    {(autopilot) => (
                      <DetailCard
                        title="Windows Autopilot"
                        description="Profile and enrollment state read from Microsoft Graph."
                      >
                        <dl class="grid gap-x-6 sm:grid-cols-2">
                          <MetaRow label="Autopilot serial">
                            <span class="font-mono text-xs">{autopilot().serial}</span>
                          </MetaRow>
                          <MetaRow label="Group tag">{autopilot().groupTag ?? "None"}</MetaRow>
                          <MetaRow label="Profile state">{autopilot().profileStatus}</MetaRow>
                          <MetaRow label="Enrollment state">{autopilot().enrollmentState}</MetaRow>
                          <MetaRow label="Entra device id">
                            <span class="break-all font-mono text-xs">
                              {autopilot().azureAdDeviceId ?? "Not joined yet"}
                            </span>
                          </MetaRow>
                          <MetaRow label="Last Autopilot sync">
                            <TimeHoverCard
                              label="Last Autopilot sync"
                              value={autopilot().lastSyncedAt}
                              display="local"
                              fallback="Never"
                              class="w-auto"
                            />
                          </MetaRow>
                        </dl>
                        <p class="mt-3 text-xs text-muted-foreground">
                          Autopilot profile and enrollment state are read from Microsoft Graph.
                          Manage imports and profiles in Settings → Management.
                        </p>
                      </DetailCard>
                    )}
                  </Show>
                  <ActivityPanel
                    events={activityEvents()}
                    loaded={settledQueryData(activity) !== undefined}
                    isError={activity.isError}
                    error={activity.error}
                    onRetry={() => void activity.refetch()}
                    hasNextPage={activity.hasNextPage}
                    isFetchingNextPage={activity.isFetchingNextPage}
                    isFetchNextPageError={activity.isFetchNextPageError}
                    onLoadMore={() => void activity.fetchNextPage()}
                  />
                  <Show when={commandRows().length > 0 || commands.isError}>
                    <CommandHistoryPanel
                      rows={visibleCommands()}
                      total={commandRows().length}
                      isError={commands.isError}
                      error={commands.error}
                      onRetry={() => void commands.refetch()}
                      hasOlder={hasOlderCommands()}
                      truncated={commandHistoryTruncated()}
                      fetchLimit={COMMAND_FETCH_LIMIT}
                      onShowOlder={() => setCommandLimit((value) => value + COMMAND_PAGE_SIZE)}
                    />
                  </Show>
                </div>

                <div class="min-w-0 space-y-4">
                  <HealthPanel
                    data={settledQueryData(health)}
                    isError={health.isError}
                    error={health.error}
                    onRetry={() => void health.refetch()}
                    proto={row()?.proto}
                    writable={writable()}
                    revokePending={revokeIdentity.isPending}
                    onRevokeIdentity={() => setConfirmAction("revoke")}
                  />

                  <EntraCompliancePanel tenantId={params.tenantId} deviceId={row()!.id} />
                  <SecurityPanel tenantId={params.tenantId} deviceId={params.deviceId} />

                  <Show when={row()!.proto === "apple"}>
                    <DetailCard
                      title="Lock screen message"
                      description="A return message and asset tag, delivered as Apple's shared-device lock screen profile to supervised iPhone and iPad devices."
                      action={
                        <Show
                          when={lockScreenSupported() ? row()!.lockScreenMessageSource : undefined}
                        >
                          {(source) => (
                            <Chip tone={source() === "policy" ? "brand" : "muted"}>
                              {source() === "policy" ? "Policy default" : "Device override"}
                            </Chip>
                          )}
                        </Show>
                      }
                    >
                      <Show
                        when={lockScreenSupported()}
                        fallback={
                          <p class="text-xs leading-relaxed text-muted-foreground">
                            Apple's shared-device lock screen profile is only available on
                            supervised iPhone and iPad devices. It is not available on macOS, tvOS,
                            Android, Windows or Apple User Enrollment (BYOD) devices.
                          </p>
                        }
                      >
                        <div class="space-y-4">
                          <Show when={!canCommand()}>
                            <p class="flex items-start gap-2 rounded-lg border border-border bg-muted/30 p-2.5 text-xs leading-relaxed text-muted-foreground">
                              <CircleAlert class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                              <span>
                                Applying a message requires the devices.command permission. You can
                                still clear this device's override back to the policy default.
                              </span>
                            </p>
                          </Show>
                          <div class="rounded-xl border border-border bg-surface/70 p-4 text-center">
                            <p class="text-xs uppercase tracking-widest text-muted-foreground">
                              {row()!.name}
                            </p>
                            <p class="mt-3 min-h-10 whitespace-pre-line text-xs leading-relaxed text-foreground">
                              {lockScreenMessage().trim() || "No lock screen message"}
                            </p>
                            <Show when={lockScreenIncludeAssetTag() && row()!.assetTag?.trim()}>
                              <p class="mt-3 font-mono text-xs text-muted-foreground">
                                Asset tag {row()!.assetTag}
                              </p>
                            </Show>
                          </div>

                          <Show when={row()!.lockScreenMessageSource === "policy"}>
                            <p class="text-xs text-muted-foreground">
                              Using the default from{" "}
                              <span class="font-medium text-foreground">
                                {row()!.lockScreenPolicyName ?? "an assigned policy"}
                              </span>
                              . Applying an edit stores a per-device override.
                            </p>
                          </Show>

                          <Show when={lockScreenProblem()}>
                            {(problem) => (
                              <p class="flex items-start gap-2 rounded-lg border border-warning/25 bg-warning/[0.07] p-2.5 text-xs leading-relaxed text-warning-foreground">
                                <CircleAlert class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" />
                                <span>{problem()}</span>
                              </p>
                            )}
                          </Show>

                          <Field label="Message">
                            <Textarea
                              value={lockScreenMessage()}
                              disabled={!writable() || !canCommand()}
                              rows={3}
                              maxlength={APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH}
                              placeholder={
                                "If found, return to the IT desk\nAsk for the asset tag below."
                              }
                              onInput={(event) => setLockScreenMessage(event.currentTarget.value)}
                            />
                          </Field>

                          <CheckboxField
                            checked={lockScreenIncludeAssetTag()}
                            onCheckedChange={setLockScreenIncludeAssetTag}
                            disabled={
                              !writable() ||
                              !canCommand() ||
                              (!lockScreenIncludeAssetTag() && !row()!.assetTag?.trim())
                            }
                            label="Include asset tag"
                            description={
                              row()!.assetTag?.trim()
                                ? "Adds this device's asset tag as AssetTagInformation under the message."
                                : lockScreenIncludeAssetTag()
                                  ? "This device has no asset tag. Turn this off to send the message without one."
                                  : "This device has no asset tag yet. Add one in Edit details to include it."
                            }
                          />

                          <div class="flex flex-wrap items-center gap-2">
                            <Show when={writable() && canCommand()}>
                              <Button
                                size="sm"
                                disabled={
                                  !lockScreenDirty() ||
                                  Boolean(lockScreenProblem()) ||
                                  applyLockScreenMessage.isPending
                                }
                                onClick={() =>
                                  applyLockScreenMessage.mutate({
                                    message: lockScreenMessage().trim(),
                                    includeAssetTag: lockScreenIncludeAssetTag(),
                                  })
                                }
                              >
                                {applyLockScreenMessage.isPending ? "Applying…" : "Apply to device"}
                              </Button>
                            </Show>
                            <Show when={writable()}>
                              <Show
                                when={
                                  row()!.lockScreenMessage !== null ||
                                  row()!.lockScreenIncludeAssetTag !== null
                                }
                              >
                                <Button
                                  size="sm"
                                  variant="outline"
                                  disabled={clearLockScreenOverride.isPending}
                                  onClick={() => clearLockScreenOverride.mutate()}
                                >
                                  {clearLockScreenOverride.isPending
                                    ? "Clearing…"
                                    : "Use policy default"}
                                </Button>
                              </Show>
                            </Show>
                            <Show when={latestLockScreenCommand()}>
                              {(entry) => (
                                <span class="ml-auto flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                                  <span>Delivery</span>
                                  <Chip
                                    tone={commandStatusTone(
                                      normalizeDeviceCommandStatus(entry().status),
                                    )}
                                  >
                                    {entry().statusLabel}
                                  </Chip>
                                  <TimeHoverCard
                                    label="Lock screen delivery"
                                    value={entry().updatedAt}
                                    focusable={false}
                                    class="w-auto whitespace-nowrap text-xs"
                                  />
                                </span>
                              )}
                            </Show>
                          </div>

                          <Show when={row()!.appliedLockScreenMessage}>
                            {(applied) => (
                              <div class="space-y-1 border-t border-border pt-3 text-xs text-muted-foreground">
                                <p>
                                  Last installed <span class="text-foreground">{applied()}</span>
                                  <Show when={row()!.appliedLockScreenAssetTag}>
                                    {" "}
                                    with asset tag{" "}
                                    <span class="font-mono text-foreground">
                                      {row()!.appliedLockScreenAssetTag}
                                    </span>
                                  </Show>
                                </p>
                                <p>
                                  <TimeHoverCard
                                    label="Lock screen applied"
                                    value={row()!.appliedLockScreenAt}
                                    display="local"
                                    fallback="Acknowledgement time not recorded"
                                    class="inline w-auto"
                                  />
                                  <Show when={row()!.appliedLockScreenName}>
                                    {" "}
                                    · device name {row()!.appliedLockScreenName}
                                  </Show>
                                </p>
                              </div>
                            )}
                          </Show>
                        </div>
                      </Show>
                    </DetailCard>
                  </Show>
                  <DetailCard
                    title="Notes"
                    description="Read-only Markdown notes saved with this device."
                    action={
                      <Show when={writable()}>
                        <Button variant="outline" size="xs" onClick={() => setEditOpen(true)}>
                          Edit
                        </Button>
                      </Show>
                    }
                  >
                    <Show
                      when={row()!.notes?.trim()}
                      fallback={
                        <p class="text-xs text-muted-foreground">
                          No notes. Add a note from Edit details.
                        </p>
                      }
                    >
                      {(content) => <Markdown content={content()} />}
                    </Show>
                  </DetailCard>
                  <UsersPanel
                    directoryUsers={directoryUsers()}
                    directoryTotal={directoryTotal()}
                    directorySearch={userSearch()}
                    onDirectorySearch={setUserSearch}
                    directoryLoading={directory.isPending}
                    directoryFetching={directory.isFetching}
                    directoryHasMore={directory.hasNextPage}
                    directoryLoadingMore={directory.isFetchingNextPage}
                    directoryLoadMoreError={directory.isFetchNextPageError}
                    onLoadMoreDirectory={loadMoreUsers}
                    directoryIsError={directory.isError}
                    directoryError={directory.error}
                    onRetryDirectory={() => void directory.refetch()}
                    selectedUsers={selectedUsers()}
                    writable={writable()}
                    onToggleUser={toggleUser}
                    savePending={saveUsers.isPending}
                    saveError={saveUsers.error}
                    onSave={() => saveUsers.mutate()}
                    usersMessage={usersMessage()}
                    proto={row()?.proto}
                    appleLoaded={settledQueryData(appleUsers) !== undefined}
                    appleUsers={settledQueryData(appleUsers)?.users ?? []}
                    appleEnrollmentMode={settledQueryData(appleUsers)?.enrollmentMode}
                    appleIsError={appleUsers.isError}
                    appleError={appleUsers.error}
                    onRetryApple={() => void appleUsers.refetch()}
                    appleActionPending={appleUserAction.isPending}
                    appleActionError={appleUserAction.error}
                    onAppleAction={(input) => appleUserAction.mutate(input)}
                    bindPending={bindAppleIdentity.isPending}
                    bindError={bindAppleIdentity.error}
                    onBindIdentity={(input) => bindAppleIdentity.mutate(input)}
                    unbindPending={unbindAppleIdentity.isPending}
                    unbindError={unbindAppleIdentity.error}
                    onUnbindIdentity={(id) => unbindAppleIdentity.mutate(id)}
                    appleMessage={appleUserMessage()}
                    canWrite={can("devices.write")}
                  />
                  <Show
                    when={
                      row()!.proto === "apple" &&
                      (supports("start-lost-mode") ||
                        supports("stop-lost-mode") ||
                        supports("play-lost-mode-sound"))
                    }
                  >
                    <LostModePanel
                      lostMode={lostMode()}
                      message={lostModeDraft.lostModeMessage()}
                      phone={lostModeDraft.lostModePhone()}
                      footnote={lostModeDraft.lostModeFootnote()}
                      onMessageChange={lostModeDraft.setLostModeMessage}
                      onPhoneChange={lostModeDraft.setLostModePhone}
                      onFootnoteChange={lostModeDraft.setLostModeFootnote}
                      supports={supports}
                      pending={command.isPending}
                      error={command.error}
                      onCommand={(payload) => command.mutate(payload)}
                    />
                  </Show>
                  <Show
                    when={
                      row()!.proto === "apple" &&
                      (supports("refresh-local-accounts") || localAccounts().length > 0)
                    }
                  >
                    <DetailCard
                      title="Local accounts"
                      description="Accounts macOS reports in /Users. Metadata only; Apple never returns passwords, home directories or keychain data."
                    >
                      <div class="space-y-3">
                        <div class="flex items-center justify-between gap-2">
                          <p class="text-xs text-muted-foreground">
                            <Show
                              when={appleState()?.localAccountsUpdatedAt}
                              fallback={<>Never refreshed</>}
                            >
                              Last refreshed{" "}
                              <TimeHoverCard
                                label="Local accounts refreshed"
                                value={appleState()!.localAccountsUpdatedAt}
                                display="utc"
                                class="inline w-auto"
                              />
                            </Show>
                          </p>
                          <Show when={supports("refresh-local-accounts")}>
                            <Button
                              variant="outline"
                              size="xs"
                              disabled={command.isPending}
                              onClick={() => command.mutate({ action: "refresh-local-accounts" })}
                            >
                              <RefreshCw class="mr-1 size-3" /> Refresh
                            </Button>
                          </Show>
                          <Show when={supports("rotate-local-admin-password")}>
                            <Button
                              variant="outline"
                              size="xs"
                              disabled={command.isPending}
                              onClick={() => {
                                if (
                                  window.confirm(
                                    "Rotate the managed local administrator password? The existing password stops working once the Mac applies the new one. You can reveal the new password after the command succeeds.",
                                  )
                                )
                                  command.mutate({ action: "rotate-local-admin-password" });
                              }}
                            >
                              Rotate password
                            </Button>
                          </Show>
                        </div>
                        <Show
                          when={localAccounts().length > 0}
                          fallback={
                            <p class="text-xs text-muted-foreground">
                              No local accounts reported yet.
                            </p>
                          }
                        >
                          <div class="divide-y divide-border rounded-lg border border-border">
                            <For each={localAccounts()}>
                              {(account) => (
                                <div class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                                  <div>
                                    <p class="font-medium text-foreground">
                                      {account.username}
                                      <Show when={account.isManaged}>
                                        <Badge variant="secondary" class="ml-2">
                                          Managed
                                        </Badge>
                                      </Show>
                                      <Show when={account.isAdmin === true}>
                                        <Badge variant="outline" class="ml-2">
                                          Admin
                                        </Badge>
                                      </Show>
                                    </p>
                                    <p class="text-xs text-muted-foreground">
                                      {account.fullName ?? "No full name"}
                                      {account.uid !== null && account.uid !== undefined
                                        ? ` · UID ${account.uid}`
                                        : ""}
                                      {account.guid ? ` · ${account.guid}` : ""}
                                    </p>
                                  </div>
                                  <div class="text-right text-xs text-muted-foreground">
                                    <p>
                                      {account.hasSecureToken === true
                                        ? "SecureToken"
                                        : account.hasSecureToken === false
                                          ? "No SecureToken"
                                          : "SecureToken unknown"}
                                    </p>
                                    <p>
                                      {account.isLoggedIn === true
                                        ? "Logged in"
                                        : account.isLoggedIn === false
                                          ? "Logged out"
                                          : "Login state unknown"}
                                    </p>
                                  </div>
                                </div>
                              )}
                            </For>
                          </div>
                        </Show>
                        <ErrorText error={command.error} />
                      </div>
                    </DetailCard>
                  </Show>
                  <Show
                    when={
                      (row()!.proto === "apple" ||
                        row()!.proto === "win" ||
                        row()!.proto === "android") &&
                      row()!.status === "enrolled" &&
                      canCommand()
                    }
                  >
                    <RemoteActionsPanel
                      proto={row()!.proto}
                      supports={supports}
                      pending={command.isPending}
                      error={command.error}
                      lockPin={lockPin()}
                      manifestUrl={manifestUrl()}
                      osUpdateAction={osUpdateAction()}
                      osUpdateDeadline={osUpdateDeadline()}
                      onManifestUrlChange={setManifestUrl}
                      onOsUpdateActionChange={setOsUpdateAction}
                      onOsUpdateDeadlineChange={setOsUpdateDeadline}
                      onCommand={(payload) => command.mutate(payload)}
                    />
                  </Show>
                </div>
              </div>
            </TabsPanel>

            <TabsPanel value="scope">
              <div
                class="grid items-start gap-4 lg:grid-cols-(--scope-grid)"
                style={{ "--scope-grid": "minmax(0,380px) minmax(0,1fr)" }}
              >
                <GroupsPanel
                  tenantId={params.tenantId}
                  loaded={membershipState() !== undefined}
                  resolved={membershipState()?.resolved ?? false}
                  isError={groupMemberships.isError}
                  error={groupMemberships.error}
                  onRetry={() => void groupMemberships.refetch()}
                  rows={membershipRows()}
                  writable={writable()}
                  membershipBusy={membershipBusy()}
                  onRemove={startRemoveFromGroup}
                  directoryLoaded={settledQueryData(groupDirectory) !== undefined}
                  groupsTotal={groupDirectoryTotal()}
                  joinableGroups={joinableGroups()}
                  selectedGroupId={selectedGroupId()}
                  onSelectGroupId={setSelectedGroupId}
                  onAdd={startAddToGroup}
                  addPending={addToGroup.isPending}
                  directoryError={groupDirectory.error}
                  actionError={addToGroup.error ?? removeFromGroup.error}
                />

                <EffectivePolicyPanel
                  tenantId={params.tenantId}
                  data={resolved()}
                  loaded={settledQueryData(effectivePolicy) !== undefined}
                  isError={effectivePolicy.isError}
                  error={effectivePolicy.error}
                  onRetry={() => void effectivePolicy.refetch()}
                  deliveryBadge={deliveryBadge}
                />
              </div>
            </TabsPanel>
          </Tabs>
        </>
      </Show>

      <Dialog
        open={confirmAction() !== null}
        onOpenChange={(open) => {
          if (!open) closeConfirm();
        }}
      >
        <DialogContent class="max-w-md">
          <DialogHeader>
            <DialogTitle>{confirmLabel()}?</DialogTitle>
            <DialogDescription>{confirmDescription()}</DialogDescription>
          </DialogHeader>
          <Show when={confirmAction() === "delete" && escrowedSecretKinds().length > 0}>
            <div class="rounded-lg border border-warning/40 bg-warning/[0.07] p-3">
              <p class="text-xs font-medium text-foreground">This device holds escrowed secrets</p>
              <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                Deleting destroys the {deviceHandoverSecretSummary(escrowedSecretKinds())}{" "}
                permanently. After the delete there is no recovery path: the handover archive is the
                only supported way to keep this material.
              </p>
              <Show
                when={canHandover()}
                fallback={
                  <p class="mt-2 text-xs leading-relaxed text-destructive">
                    Your role cannot export escrowed secrets, so this delete is blocked. Ask a
                    tenant owner to grant the <span class="font-mono">devices.handover</span>{" "}
                    permission or perform the handover.
                  </p>
                }
              >
                <Button
                  size="sm"
                  class="mt-2"
                  onClick={() => {
                    closeConfirm();
                    setHandoverOpen(true);
                  }}
                >
                  Hand over device first
                </Button>
              </Show>
            </div>
          </Show>
          <Show when={confirmAction() === "unenroll" && escrowedSecretKinds().length > 0}>
            <p class="rounded-lg border border-border bg-surface p-3 text-xs leading-relaxed text-muted-foreground">
              Unenrolling keeps the escrowed {deviceHandoverSecretSummary(escrowedSecretKinds())} in
              Mattrax. If you are returning the hardware, use{" "}
              <span class="font-medium text-foreground">Hand over</span> first so the secrets leave
              with it.
            </p>
          </Show>
          <Show when={confirmAction() === "delete" && handoverImpact.isPending}>
            <p class="text-xs text-muted-foreground">Checking for escrowed secrets…</p>
          </Show>
          <Show when={confirmAction() === "delete" && handoverImpact.error}>
            <ErrorText error={handoverImpact.error} />
          </Show>
          <p class="text-sm text-muted-foreground">
            Type <span class="font-mono font-medium">{row()?.name}</span> to confirm.
          </p>
          <Input value={confirmName()} onInput={(e) => setConfirmName(e.currentTarget.value)} />
          <ErrorText error={unenroll.error || remove.error || revokeIdentity.error} />
          <DialogFooter>
            <Button variant="outline" onClick={closeConfirm}>
              Cancel
            </Button>
            <Button
              variant="destructive"
              disabled={
                confirmName() !== row()?.name ||
                confirmPending() ||
                deleteBlocked() ||
                deleteCheckBlocked()
              }
              onClick={confirmDestructive}
            >
              {confirmPending() ? "Working…" : confirmLabel()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <DeviceHandoverDialog
        open={handoverOpen()}
        onOpenChange={setHandoverOpen}
        ids={params.deviceId ? [params.deviceId] : []}
        target={row()?.name ?? "this device"}
        onExported={() => void invalidate()}
      />

      <Dialog
        open={recoveryDialogOpen()}
        onOpenChange={(open) => {
          if (!open) closeRecoveryDialog();
          else setRecoveryDialogOpen(true);
        }}
      >
        <DialogContent class="max-w-lg">
          <DialogHeader>
            <DialogTitle>Reveal FileVault recovery key</DialogTitle>
            <DialogDescription>
              This key can unlock the encrypted disk on this device. Viewing it is recorded in the
              tenant audit log. Do not store it in insecure places.
            </DialogDescription>
          </DialogHeader>
          <Show
            when={recoveryKey()}
            fallback={
              <>
                <p class="text-sm text-muted-foreground">
                  Mattrax will decrypt the escrowed key for <strong>{row()?.name}</strong>.
                </p>
                <ErrorText error={revealRecoveryKey.error} />
                <DialogFooter>
                  <Button variant="outline" onClick={closeRecoveryDialog}>
                    Cancel
                  </Button>
                  <Button
                    disabled={revealRecoveryKey.isPending}
                    onClick={() => revealRecoveryKey.mutate()}
                  >
                    {revealRecoveryKey.isPending ? "Decrypting…" : "Reveal key"}
                  </Button>
                </DialogFooter>
              </>
            }
          >
            {(key) => (
              <>
                <div class="flex items-start gap-2">
                  <code class="min-w-0 flex-1 break-all rounded-md bg-surface p-3 font-mono text-sm">
                    {key()}
                  </code>
                  <Button variant="outline" size="sm" onClick={() => void copyRecoveryKey()}>
                    {recoveryCopied() ? "Copied" : "Copy"}
                  </Button>
                </div>
                <p class="text-xs text-muted-foreground">
                  Last received{" "}
                  <TimeHoverCard
                    label="Recovery key received"
                    value={row()?.recoveryKeyUpdatedAt}
                    display="local"
                    class="inline w-auto"
                  />
                  <Show when={row()?.recoveryKeyRotatedAt}>
                    {" "}
                    · rotated{" "}
                    <TimeHoverCard
                      label="Recovery key rotated"
                      value={row()?.recoveryKeyRotatedAt}
                      display="local"
                      class="inline w-auto"
                    />
                  </Show>
                </p>
                <DialogFooter>
                  <Button variant="outline" onClick={closeRecoveryDialog}>
                    Close
                  </Button>
                </DialogFooter>
              </>
            )}
          </Show>
        </DialogContent>
      </Dialog>

      <Dialog
        open={localAdminOpen()}
        onOpenChange={(open) => {
          if (!open) closeLocalAdminDialog();
          else setLocalAdminOpen(true);
        }}
      >
        <DialogContent class="max-w-lg">
          <DialogHeader>
            <DialogTitle>Reveal managed local administrator</DialogTitle>
            <DialogDescription>
              This device was prepared from Setup Assistant. The account is a hidden local
              administrator; viewing its password is recorded in the tenant audit log.
            </DialogDescription>
          </DialogHeader>
          <Show
            when={localAdminPassword()}
            fallback={
              <>
                <ErrorText error={revealLocalAdmin.error} />
                <DialogFooter>
                  <Button variant="outline" onClick={closeLocalAdminDialog}>
                    Cancel
                  </Button>
                  <Button
                    disabled={revealLocalAdmin.isPending}
                    onClick={() => revealLocalAdmin.mutate()}
                  >
                    {revealLocalAdmin.isPending ? "Decrypting…" : "Reveal password"}
                  </Button>
                </DialogFooter>
              </>
            }
          >
            {(password) => (
              <>
                <dl class="space-y-3 text-sm">
                  <div class="flex items-center justify-between gap-4">
                    <dt class="text-muted-foreground">Username</dt>
                    <dd class="font-mono">{row()?.localAdminUsername ?? "mattrax-admin"}</dd>
                  </div>
                  <div class="flex items-start justify-between gap-4">
                    <dt class="pt-2 text-muted-foreground">Password</dt>
                    <dd class="min-w-0 flex-1">
                      <code class="block break-all rounded-md bg-surface p-3 font-mono text-sm">
                        {password()}
                      </code>
                    </dd>
                  </div>
                </dl>
                <p class="text-xs text-muted-foreground">
                  Last generated{" "}
                  <TimeHoverCard
                    label="Local admin generated"
                    value={row()?.localAdminUpdatedAt}
                    display="local"
                    class="inline w-auto"
                  />
                </p>
                <DialogFooter>
                  <Button variant="outline" onClick={closeLocalAdminDialog}>
                    Close
                  </Button>
                </DialogFooter>
              </>
            )}
          </Show>
        </DialogContent>
      </Dialog>

      <Sheet
        open={editOpen()}
        onOpenChange={(open) =>
          open ? setEditOpen(true) : unsaved.confirm(() => setEditOpen(false))
        }
      >
        <SheetContent side="right" class="w-full sm:max-w-md">
          <SheetHeader>
            <SheetTitle>Edit device details</SheetTitle>
            <SheetDescription>
              The management name, asset tag and Markdown notes are saved with this device. On
              supported Apple devices the name can also be pushed to the device itself.
            </SheetDescription>
          </SheetHeader>
          <form
            class="flex min-h-0 flex-1 flex-col"
            onSubmit={(event) => {
              event.preventDefault();
              save.mutate();
            }}
          >
            <div class="flex-1 space-y-4 overflow-y-auto pb-4">
              <Field label="Name">
                <Input
                  disabled={!writable()}
                  value={name()}
                  onInput={(event) => setName(event.currentTarget.value)}
                />
              </Field>
              <Show when={canApplyName()}>
                <CheckboxField
                  checked={applyName()}
                  onCheckedChange={setApplyName}
                  disabled={!writable()}
                  label="Apply name to device"
                  description="Rename the device itself and re-apply it on check-in while the reported name differs. Only supervised Apple devices accept this command, and Mattrax cannot detect supervision, so this stays off until you enable it."
                />
              </Show>
              <Field label="Asset tag">
                <Input
                  disabled={!writable()}
                  value={assetTag()}
                  onInput={(event) => setAssetTag(event.currentTarget.value)}
                />
              </Field>
              <Field label="Notes" hint="Markdown is supported.">
                <Textarea
                  disabled={!writable()}
                  class="min-h-40"
                  value={notes()}
                  onInput={(event) => setNotes(event.currentTarget.value)}
                />
              </Field>
              <ErrorText error={save.error} />
            </div>
            <SheetFooter>
              <div class="flex justify-end gap-2">
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => unsaved.confirm(() => setEditOpen(false))}
                >
                  Cancel
                </Button>
                <Show when={writable()}>
                  <Button type="submit" disabled={save.isPending}>
                    {save.isPending ? "Saving…" : "Save changes"}
                  </Button>
                </Show>
              </div>
            </SheetFooter>
          </form>
        </SheetContent>
      </Sheet>
    </Page>
  );
}

/**
 * Custom attribute values for one device.
 *
 * Every field is edited inline. Saving sends only the keys that changed: an
 * emptied field is sent as `null` (an explicit clear), untouched keys are left
 * alone. The server re-validates type, options and requiredness.
 */
const attributeInputType = (type: string): "text" | "number" | "date" => {
  if (type === "number") return "number";

  if (type === "date") return "date";

  return "text";
};

const attributeOptionLabel = (type: string, option: string) => {
  if (type !== "boolean") return option;

  return option === "true" ? "Yes" : "No";
};

function DeviceAttributesPanel(props: {
  tenantId: string;
  deviceId: string;
  proto: string;
  values: Record<string, string | null> | undefined;
  writable: boolean;
  /** "Collect now" queues a script run, so it needs scripts.write. */
  collectAllowed: boolean;
}) {
  // Test seam: lookups and notices come from the page context.
  const deps = useDevicePageDeps();
  const { enterprise, toast } = deps;
  const { ErrorText } = deps.common;
  const queryClient = useQueryClient();

  const definitions = useQuery(() => enterpriseQueries.attributes(props.tenantId));

  // Collection state is a separate read so the device payload stays the same
  // shape; the panel is the only place that needs it.
  const collection = useQuery(() =>
    enterpriseQueries.deviceAttributeCollection(props.tenantId, props.deviceId),
  );

  const collect = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (attributeId: string) =>
      enterprise.collectDeviceAttribute(props.tenantId, props.deviceId, attributeId),
    onSuccess: () => {
      toast.success("Collection requested", {
        description: "The value updates when the device reports the run.",
      });
    },
    onError: (cause) => setError(cause),
  }));

  const [draft, setDraft] = createSignal<Record<string, string>>({});
  const [baseline, setBaseline] = createSignal<Record<string, string>>({});
  const [cleared, setCleared] = createSignal<Record<string, boolean>>({});

  const [error, setError] = createSignal<unknown>();

  // Seed once per device. A background refetch produces a new `values`
  // object and used to wipe an in-progress edit (for example after Sync).
  let seededDeviceId: string | undefined;

  createEffect(
    () => ({ id: props.deviceId, values: props.values }),
    ({ id, values }) => {
      if (seededDeviceId === id || values === undefined) return;

      const next: Record<string, string> = {};

      for (const [key, value] of Object.entries(values)) if (value !== null) next[key] = value;

      seededDeviceId = id;
      setDraft(next);
      setBaseline(next);
      setCleared({});
    },
  );

  const visible = () =>
    (settledQueryData(definitions)?.rows ?? []).filter(
      (definition) => definition.visibility === "visible",
    );

  const dirty = () => {
    const current = draft();
    const original = baseline();
    const clearedKeys = cleared();

    return (
      Object.keys(clearedKeys).some((key) => clearedKeys[key]) ||
      Object.keys(current).some((key) => current[key] !== (original[key] ?? "")) ||
      Object.keys(original).some((key) => !(key in current))
    );
  };

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => {
      const current = draft();
      const original = baseline();
      const values: Record<string, string | null> = {};

      for (const definition of visible()) {
        // A script owns its value; sending it would be rejected by the API.
        if (definition.source === "script") continue;

        const next = current[definition.key] ?? "";
        const previous = original[definition.key] ?? "";

        if (next === previous && !cleared()[definition.key]) continue;

        values[definition.key] = next.trim() === "" ? null : next;
      }

      return enterprise.setDeviceAttributes(props.tenantId, props.deviceId, { values });
    },
    onSuccess: async () => {
      setCleared({});
      await queryClient.invalidateQueries({
        queryKey: enterpriseKeys.item(props.tenantId, "device", props.deviceId),
      });
      await queryClient.invalidateQueries({
        queryKey: enterpriseKeys.entitySummary(props.tenantId, "device", props.deviceId),
      });
      await queryClient.invalidateQueries({
        queryKey: enterpriseKeys.deviceSearch(props.tenantId),
      });
      toast.success("Device attributes saved");
    },
    onError: (cause) => setError(cause),
  }));

  return (
    <DetailCard
      title="Attributes"
      description="Organisation-specific fields from this tenant's attribute registry."
      action={
        <Show when={props.writable && visible().length > 0}>
          <Button
            size="sm"
            disabled={!dirty() || save.isPending}
            onClick={() => {
              setError(undefined);
              save.mutate();
            }}
          >
            {save.isPending ? "Saving…" : "Save attributes"}
          </Button>
        </Show>
      }
      flush
    >
      <Show
        when={visible().length > 0}
        fallback={
          <p class="px-4 py-4 text-xs text-muted-foreground">
            {definitions.isPending ? (
              "Loading attributes…"
            ) : (
              <>
                No attributes are defined for this tenant.{" "}
                <a
                  class="underline decoration-border underline-offset-4 hover:text-foreground"
                  href={`/t/${props.tenantId}/settings/attributes`}
                >
                  Create one in Settings → Attributes
                </a>
                .
              </>
            )}
          </p>
        }
      >
        <div class="divide-y divide-border">
          <For each={visible()}>
            {(definition: AttributeDefinitionRow) => {
              const value = () => draft()[definition.key] ?? "";

              const collectionState = () =>
                settledQueryData(collection)?.collection[definition.key];

              const isCleared = () => Boolean(cleared()[definition.key]);

              const setValue = (next: string) => {
                setDraft({ ...draft(), [definition.key]: next });
                setCleared({ ...cleared(), [definition.key]: false });
              };

              return (
                <div
                  class="grid gap-1.5 px-4 py-2.5 sm:grid-cols-(--definition-grid) sm:items-start sm:gap-4"
                  style={{ "--definition-grid": "220px minmax(0,1fr)" }}
                >
                  <div class="min-w-0">
                    <p class="text-xs font-medium text-foreground">{definition.label}</p>
                    <p class="font-mono text-xs text-muted-foreground">{definition.key}</p>
                    <Show when={definition.required}>
                      <p class="text-xs text-warning">Required</p>
                    </Show>
                    <Show when={definition.source !== "manual"}>
                      <p class="text-xs text-muted-foreground">
                        {definition.source === "script"
                          ? "Script-sourced · read-only"
                          : "Directory (no connector yet)"}
                      </p>
                    </Show>
                  </div>
                  <div class="flex flex-wrap items-start gap-2">
                    <Show
                      when={definition.source !== "script"}
                      fallback={
                        <>
                          <div class="min-w-0 flex-1 space-y-0.5">
                            <p class="text-xs text-foreground">
                              {value() || (
                                <span class="text-muted-foreground">No value collected yet</span>
                              )}
                            </p>
                            <p class="text-xs text-muted-foreground">
                              From script
                              {definition.scriptName ? ` · ${definition.scriptName}` : ""}
                              <Show
                                when={collectionState()?.lastCollectedAt}
                                fallback={" · not collected yet"}
                              >
                                {" · last collected "}
                                <TimeHoverCard
                                  label="Last collected"
                                  value={collectionState()!.lastCollectedAt}
                                  display="local"
                                  class="inline w-auto"
                                />
                              </Show>
                            </p>
                            <Show when={collectionState()?.lastError}>
                              <p class="text-xs text-destructive">{collectionState()!.lastError}</p>
                            </Show>
                          </div>
                          <Button
                            variant="outline"
                            size="xs"
                            class="shrink-0"
                            disabled={
                              !props.writable ||
                              !props.collectAllowed ||
                              props.proto !== "apple" ||
                              collect.isPending
                            }
                            title={
                              props.proto !== "apple"
                                ? "Script attribute collection is not supported on this platform yet."
                                : !props.collectAllowed
                                  ? "Your role does not include the scripts.write permission."
                                  : undefined
                            }
                            onClick={() => {
                              setError(undefined);
                              collect.mutate(definition.id);
                            }}
                          >
                            {props.proto === "apple" ? "Collect now" : "Unsupported"}
                          </Button>
                        </>
                      }
                    >
                      <Show
                        when={definition.type === "select" || definition.type === "boolean"}
                        fallback={
                          <Input
                            class="h-7"
                            type={attributeInputType(definition.type)}
                            aria-label={definition.label}
                            disabled={!props.writable}
                            value={value()}
                            onInput={(event) => setValue(event.currentTarget.value)}
                          />
                        }
                      >
                        <NativeSelect
                          class="h-7"
                          aria-label={definition.label}
                          disabled={!props.writable}
                          value={value()}
                          onChange={(event) => setValue(event.currentTarget.value)}
                        >
                          <option value="">No value</option>
                          <For
                            each={
                              definition.type === "boolean"
                                ? ["true", "false"]
                                : (definition.options ?? [])
                            }
                          >
                            {(option) => (
                              <option value={option}>
                                {attributeOptionLabel(definition.type, option)}
                              </option>
                            )}
                          </For>
                        </NativeSelect>
                      </Show>
                      <Show when={props.writable && value() !== ""}>
                        <Button
                          variant="ghost"
                          size="xs"
                          class="shrink-0"
                          onClick={() => {
                            setDraft({ ...draft(), [definition.key]: "" });
                            setCleared({ ...cleared(), [definition.key]: true });
                          }}
                          aria-label={`Clear ${definition.label}`}
                        >
                          Clear
                        </Button>
                      </Show>
                      <Show when={isCleared()}>
                        <span class="pt-1.5 text-xs text-warning">Cleared</span>
                      </Show>
                    </Show>
                  </div>
                </div>
              );
            }}
          </For>
        </div>
      </Show>
      <div class="px-4 pb-3">
        <ErrorText error={error()} />
        <ErrorText error={definitions.error} />
        <ErrorText error={collection.error} />
      </div>
    </DetailCard>
  );
}
