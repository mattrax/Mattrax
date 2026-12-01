import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import type {
  OsPolicyPlatform,
  TenantOsPolicyPlatform,
  WindowsUpdateSettingsPayload,
} from "@mattrax/enterprise-domain/client";
import { Badge, NativeSelect } from "@mattrax/ui";
import { ErrorText, Field, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import { Button } from "@mattrax/ui";
import { Input } from "@mattrax/ui";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { preloadPage } from "~/lib/page-data";
import { queryClient } from "~/lib/query-client";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";
import { toast } from "~/components/toast";

export const route = {
  preload: ({ params, intent }: RoutePreloadFuncArgs) => {
    if (intent === "initial") return;

    return preloadPage([
      () => queryClient.ensureQueryData(enterpriseQueries.osPolicy(params.tenantId)),
    ]);
  },
};

type Draft = {
  minimumVersion: string;
  enforcement: "off" | "warn" | "enforce";
  deferralDays: string;
};

/**
 * Windows-specific settings. Kept as strings while editing so a half-typed
 * number does not become zero behind the operator's back; the save handler
 * converts and the API clamps the ranges.
 */
type WindowsDraft = {
  qualityDeferralDays: string;
  qualityDeadlineDays: string;
  qualityGraceDays: string;
  qualityPauseUntil: string;
  featureTargetVersion: string;
  featureTargetProduct: string;
  featureDeferralDays: string;
  featureDeadlineDays: string;
  featureGraceDays: string;
  featureRolloutStartAt: string;
  featurePauseUntil: string;
  driverMode: "automatic" | "defer";
  expediteKbId: string;
  expediteStartsAt: string;
  expediteEndsAt: string;
  expediteDeadlineDays: string;
};

/** Render an ISO instant for a `datetime-local` input in the browser zone. */
const localDateTime = (value: string | null) => {
  if (!value) return "";

  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return "";

  const pad = (part: number) => String(part).padStart(2, "0");

  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(
    date.getHours(),
  )}:${pad(date.getMinutes())}`;
};

/** A blank `datetime-local` means "no date", not "the epoch". */
const isoDateTime = (value: string) => {
  const trimmed = value.trim();
  if (!trimmed) return null;

  const date = new Date(trimmed);
  return Number.isFinite(date.getTime()) ? date.toISOString() : null;
};

const windowsDraftFrom = (settings: WindowsUpdateSettingsPayload): WindowsDraft => ({
  qualityDeferralDays: String(settings.qualityDeferralDays),
  qualityDeadlineDays: String(settings.qualityDeadlineDays),
  qualityGraceDays: String(settings.qualityGraceDays),
  qualityPauseUntil: localDateTime(settings.qualityPauseUntil),
  featureTargetVersion: settings.featureTargetVersion ?? "",
  featureTargetProduct: settings.featureTargetProduct ?? "",
  featureDeferralDays: String(settings.featureDeferralDays),
  featureDeadlineDays: String(settings.featureDeadlineDays),
  featureGraceDays: String(settings.featureGraceDays),
  featureRolloutStartAt: localDateTime(settings.featureRolloutStartAt),
  featurePauseUntil: localDateTime(settings.featurePauseUntil),
  driverMode: settings.driverMode,
  expediteKbId: settings.expediteKbId ?? "",
  expediteStartsAt: localDateTime(settings.expediteStartsAt),
  expediteEndsAt: localDateTime(settings.expediteEndsAt),
  expediteDeadlineDays: String(settings.expediteDeadlineDays ?? 0),
});

const numberOrZero = (value: string) => {
  const parsed = Number.parseInt(value || "0", 10);
  return Number.isFinite(parsed) ? parsed : 0;
};

const draftFrom = (platform: TenantOsPolicyPlatform): Draft => ({
  minimumVersion: platform.minimumVersion ?? "",
  enforcement: platform.enforcement,
  deferralDays: String(platform.deferralDays),
});

const platformLabel = (platform: OsPolicyPlatform) => {
  switch (platform) {
    case "macos":
      return "macOS";
    case "ios":
      return "iOS";
    case "ipados":
      return "iPadOS";
    case "windows":
      return "Windows";
    case "android":
      return "Android";
  }
};

const versionExample = (platform: OsPolicyPlatform) => {
  switch (platform) {
    case "windows":
      return "10.0.22631";
    case "android":
      return "14";
    case "ios":
    case "ipados":
      return "18.1";
    default:
      return "14.6";
  }
};

const enforcementVariant = (value: Draft["enforcement"]): "warning" | "info" | "outline" => {
  switch (value) {
    case "enforce":
      return "warning";
    case "warn":
      return "info";
    default:
      return "outline";
  }
};

const enforcementLabel = (value: Draft["enforcement"]) => {
  switch (value) {
    case "off":
      return "Off";
    case "warn":
      return "Warn";
    case "enforce":
      return "Enforce";
  }
};

/**
 * Tenant-wide OS policy.
 *
 * The page is deliberately explicit about what `enforce` does on each
 * platform: Apple platforms deliver the DDM software-update enforcement
 * declaration (with an explicit ScheduleOSUpdate fallback), while
 * Windows/Android only have update rings. Claiming otherwise would be a lie
 * the fleet view repeats.
 */
export default function OsUpdateSettingsPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("devices.write");

  const policy = useQuery(() => enterpriseQueries.osPolicy(params.tenantId));

  const windowsPolicy = useQuery(() =>
    enterpriseQueries.windowsUpdatePolicy(params.tenantId),
  );

  const [windowsDraft, setWindowsDraft] = createSignal<WindowsDraft | null>(null);

  createEffect(
    () => windowsPolicy.data,
    (data) => {
      if (!data) return;

      setWindowsDraft(windowsDraftFrom(data.settings));
    },
  );

  const draftWindows = (): WindowsDraft =>
    windowsDraft() ??
    windowsDraftFrom({
      qualityDeferralDays: 0,
      qualityDeadlineDays: 0,
      qualityGraceDays: 0,
      qualityPauseUntil: null,
      featureTargetVersion: null,
      featureTargetProduct: null,
      featureDeferralDays: 0,
      featureDeadlineDays: 0,
      featureGraceDays: 0,
      featureRolloutStartAt: null,
      featurePauseUntil: null,
      driverMode: "automatic",
      expediteKbId: null,
      expediteStartsAt: null,
      expediteEndsAt: null,
      expediteDeadlineDays: null,
    });

  const updateWindowsDraft = (patch: Partial<WindowsDraft>) =>
    setWindowsDraft({ ...draftWindows(), ...patch });

  const saveWindows = useMutation(() => ({
    mutationFn: () => {
      const draft = draftWindows();

      return enterprise.patchWindowsUpdatePolicy(params.tenantId, {
        qualityDeferralDays: numberOrZero(draft.qualityDeferralDays),
        qualityDeadlineDays: numberOrZero(draft.qualityDeadlineDays),
        qualityGraceDays: numberOrZero(draft.qualityGraceDays),
        qualityPauseUntil: isoDateTime(draft.qualityPauseUntil),
        featureTargetVersion: draft.featureTargetVersion.trim() || null,
        featureTargetProduct: draft.featureTargetProduct.trim() || null,
        featureDeferralDays: numberOrZero(draft.featureDeferralDays),
        featureDeadlineDays: numberOrZero(draft.featureDeadlineDays),
        featureGraceDays: numberOrZero(draft.featureGraceDays),
        featureRolloutStartAt: isoDateTime(draft.featureRolloutStartAt),
        featurePauseUntil: isoDateTime(draft.featurePauseUntil),
        driverMode: draft.driverMode,
        expediteKbId: draft.expediteKbId.trim() || null,
        expediteStartsAt: isoDateTime(draft.expediteStartsAt),
        expediteEndsAt: isoDateTime(draft.expediteEndsAt),
        expediteDeadlineDays: draft.expediteKbId.trim()
          ? numberOrZero(draft.expediteDeadlineDays)
          : null,
      });
    },
    onSuccess: async () => {
      toast.success("Windows update policy saved");
      await qc.invalidateQueries({
        queryKey: enterpriseKeys.windowsUpdatePolicy(params.tenantId),
      });
      await qc.invalidateQueries({ queryKey: enterpriseKeys.osFleet(params.tenantId) });
    },
  }));

  const [drafts, setDrafts] = createSignal<Record<string, Draft>>({});

  createEffect(
    () => policy.data,
    (data) => {
      if (!data) return;

      setDrafts(
        Object.fromEntries(data.platforms.map((entry) => [entry.platform, draftFrom(entry)])),
      );
    },
  );

  const draftFor = (platform: OsPolicyPlatform): Draft =>
    drafts()[platform] ?? {
      minimumVersion: "",
      enforcement: "off",
      deferralDays: "0",
    };

  const updateDraft = (platform: OsPolicyPlatform, patch: Partial<Draft>) =>
    setDrafts((current) => ({
      ...current,
      [platform]: { ...draftFor(platform), ...patch },
    }));

  const save = useMutation(() => ({
    mutationFn: (platform: OsPolicyPlatform) => {
      const draft = draftFor(platform);
      const minimumVersion = draft.minimumVersion.trim() || null;
      const deferralDays = Number.parseInt(draft.deferralDays || "0", 10);

      return enterprise.patchTenantOsPolicy(params.tenantId, {
        platforms: [
          {
            platform,
            minimumVersion,
            enforcement: draft.enforcement,
            deferralDays: Number.isFinite(deferralDays) ? deferralDays : 0,
          },
        ],
      });
    },
    onSuccess: async () => {
      toast.success("OS policy saved");
      await qc.invalidateQueries({ queryKey: enterpriseKeys.osPolicy(params.tenantId) });
      await qc.invalidateQueries({ queryKey: enterpriseKeys.osFleet(params.tenantId) });
    },
  }));

  return (
    <div class="grid gap-4">
      <Show when={!writable()}>
        <ReadOnlyNotice>Your role can view the OS policy but not change it.</ReadOnlyNotice>
      </Show>

      <QueryError error={policy.error} onRetry={() => void policy.refetch()} />

      <For each={policy.data?.platforms ?? []}>
        {(platform) => {
          const draft = () => draftFor(platform.platform);

          const enforcingWithoutMinimum = () =>
            draft().enforcement !== "off" && draft().minimumVersion.trim().length === 0;

          const canEnforceMinimum = () => platform.capability.minimumVersionEnforced;

          return (
            <Panel
              title={`${platformLabel(platform.platform)} minimum version`}
              description={platform.capability.description}
              actions={
                <div class="flex items-center gap-2">
                  <Badge variant={enforcementVariant(draft().enforcement)}>
                    {enforcementLabel(draft().enforcement)}
                  </Badge>
                  <Show when={platform.updatedAt}>
                    {(updatedAt) => (
                      <span class="text-xs text-muted-foreground">
                        Saved{" "}
                        <TimeHoverCard
                          label="Saved"
                          value={updatedAt()}
                          display="local"
                          class="inline w-auto"
                        />
                      </span>
                    )}
                  </Show>
                </div>
              }
            >
              <div class="grid gap-4 p-4 sm:grid-cols-2">
                <Field
                  label="Minimum version"
                  hint={`Dotted version, for example ${versionExample(platform.platform)}.`}
                >
                  <Input
                    value={draft().minimumVersion}
                    disabled={!writable()}
                    placeholder={versionExample(platform.platform)}
                    onInput={(event) =>
                      updateDraft(platform.platform, { minimumVersion: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field label="Enforcement">
                  <NativeSelect
                    value={draft().enforcement}
                    disabled={!writable()}
                    onChange={(event) => {
                      const value = event.currentTarget.value;

                      if (value === "off" || value === "warn" || value === "enforce")
                        updateDraft(platform.platform, { enforcement: value });
                    }}
                  >
                    <option value="off">Off — report nothing</option>
                    <option value="warn">Warn — report, do not change devices</option>
                    <option value="enforce">Enforce — apply the update policy</option>
                  </NativeSelect>
                </Field>
                <Field
                  label="Deferral window"
                  hint={
                    platform.capability.deferralEnforced
                      ? "Days devices get before they count as below minimum. Saving restarts the window."
                      : "Retained for reporting, but this platform cannot apply a deferral deadline."
                  }
                >
                  <Input
                    type="number"
                    min="0"
                    max="365"
                    value={draft().deferralDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateDraft(platform.platform, { deferralDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <div class="flex items-end">
                  <Button
                    size="sm"
                    disabled={!writable() || save.isPending || enforcingWithoutMinimum()}
                    onClick={() => save.mutate(platform.platform)}
                  >
                    Save {platformLabel(platform.platform)}
                  </Button>
                </div>
              </div>

              <div class="border-t border-border bg-surface px-4 py-3">
                <p class="text-xs leading-relaxed text-muted-foreground">
                  <span class="font-medium text-foreground">What enforce does here. </span>
                  {platform.capability.description}
                </p>
                <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                  <span class="font-medium text-foreground">Limitation. </span>
                  {platform.capability.limitation}
                </p>
                <Show when={draft().enforcement === "enforce" && !canEnforceMinimum()}>
                  <p class="mt-2 text-xs leading-relaxed text-warning">
                    This platform has no minimum-version enforcement. Enforcing still applies its
                    update policy, and the minimum remains a compliance check.
                  </p>
                </Show>
                <Show when={enforcingWithoutMinimum()}>
                  <p class="mt-2 text-xs leading-relaxed text-warning">
                    Enter a minimum version before switching this platform on.
                  </p>
                </Show>
              </div>

              <Show when={save.error && save.variables === platform.platform}>
                <div class="px-4 pb-3">
                  <ErrorText error={save.error} />
                </div>
              </Show>
            </Panel>
          );
        }}
      </For>

      <Show when={windowsPolicy.data}>
        {(windows) => {
          const draft = () => draftWindows();
          const capability = () => windows().capability;
          const target = () => windows().featureTarget;

          return (
            <Panel
              title="Windows update rings"
              description="One tenant-wide ring with no group or device priority: feature updates, drivers and an expedited quality window. These are delivered as Windows Update for Business CSP settings on the next check-in; the minimum version above remains a compliance check."
              actions={
                <Badge variant={windows().applies ? "info" : "outline"}>
                  {windows().applies ? "Applied" : "Not applied — enforce Windows above"}
                </Badge>
              }
            >
              <div class="grid gap-4 p-4 sm:grid-cols-2">
                <Field
                  label="Quality deferral (days)"
                  hint="0–30 days. Windows 10 and 11 honour this only while automatic updates are on."
                >
                  <Input
                    type="number"
                    min="0"
                    max="30"
                    value={draft().qualityDeferralDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ qualityDeferralDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field label="Quality deadline (days)" hint="0 installs as soon as the update is offered.">
                  <Input
                    type="number"
                    min="0"
                    max="30"
                    value={draft().qualityDeadlineDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ qualityDeadlineDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field
                  label="Quality restart grace (days)"
                  hint="0–7 days after the deadline before Windows forces a restart."
                >
                  <Input
                    type="number"
                    min="0"
                    max="7"
                    value={draft().qualityGraceDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ qualityGraceDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field label="Pause quality updates until" hint="At most 35 days from now. Windows caps a pause at 35 days, so an active window is re-armed while it remains in the future.">
                  <Input
                    type="datetime-local"
                    value={draft().qualityPauseUntil}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ qualityPauseUntil: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field
                  label="Driver policy"
                  hint="Windows MDM can include or exclude driver-classified updates. Per-driver approval needs the Microsoft Graph deployment service."
                >
                  <NativeSelect
                    value={draft().driverMode}
                    disabled={!writable()}
                    onChange={(event) => {
                      const value = event.currentTarget.value;
                      if (value === "automatic" || value === "defer")
                        updateWindowsDraft({ driverMode: value });
                    }}
                  >
                    <option value="automatic">Automatic — include drivers in quality updates</option>
                    <option value="defer">Defer — exclude drivers from quality updates</option>
                  </NativeSelect>
                </Field>
                <Field
                  label="Feature target version"
                  hint="A Windows release marker such as 24H2, or an exact build such as 10.0.26100."
                >
                  <Input
                    value={draft().featureTargetVersion}
                    placeholder="24H2"
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ featureTargetVersion: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field label="Feature target product" hint="Windows 11 or Windows 10. Required with the version.">
                  <NativeSelect
                    value={draft().featureTargetProduct}
                    disabled={!writable()}
                    onChange={(event) =>
                      updateWindowsDraft({ featureTargetProduct: event.currentTarget.value })
                    }
                  >
                    <option value="">None</option>
                    <option value="Windows 11">Windows 11</option>
                    <option value="Windows 10">Windows 10</option>
                  </NativeSelect>
                </Field>
                <Field label="Feature deferral (days)" hint="0–365 days before the feature update is offered.">
                  <Input
                    type="number"
                    min="0"
                    max="365"
                    value={draft().featureDeferralDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ featureDeferralDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field label="Feature deadline (days)" hint="0–30 days after the update is offered.">
                  <Input
                    type="number"
                    min="0"
                    max="30"
                    value={draft().featureDeadlineDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ featureDeadlineDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field
                  label="Feature restart grace (days)"
                  hint="0–7 days after the feature deadline before Windows forces a restart."
                >
                  <Input
                    type="number"
                    min="0"
                    max="7"
                    value={draft().featureGraceDays}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ featureGraceDays: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field
                  label="Hold feature updates until"
                  hint="A rollout window. Devices keep their current release until this date."
                >
                  <Input
                    type="datetime-local"
                    value={draft().featureRolloutStartAt}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ featureRolloutStartAt: event.currentTarget.value })
                    }
                  />
                </Field>
                <Field label="Pause feature updates until" hint="At most 60 days. Do not combine with a rollout start.">
                  <Input
                    type="datetime-local"
                    value={draft().featurePauseUntil}
                    disabled={!writable()}
                    onInput={(event) =>
                      updateWindowsDraft({ featurePauseUntil: event.currentTarget.value })
                    }
                  />
                </Field>
              </div>

              <div class="border-t border-border p-4">
                <h3 class="text-sm font-medium text-foreground">Expedited security update</h3>
                <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                  Windows MDM cannot target a single KB. An active window accelerates the whole quality ring by
                  clearing the deferral, pause and grace period; the KB is recorded for the audit trail.
                </p>
                <div class="mt-3 grid gap-4 sm:grid-cols-2">
                  <Field label="KB number" hint="For example KB5040442.">
                    <Input
                      value={draft().expediteKbId}
                      placeholder="KB5040442"
                      disabled={!writable()}
                      onInput={(event) =>
                        updateWindowsDraft({ expediteKbId: event.currentTarget.value })
                      }
                    />
                  </Field>
                  <Field label="Expedite deadline (days)">
                    <Input
                      type="number"
                      min="0"
                      max="30"
                      value={draft().expediteDeadlineDays}
                      disabled={!writable()}
                      onInput={(event) =>
                        updateWindowsDraft({ expediteDeadlineDays: event.currentTarget.value })
                      }
                    />
                  </Field>
                  <Field label="Window starts">
                    <Input
                      type="datetime-local"
                      value={draft().expediteStartsAt}
                      disabled={!writable()}
                      onInput={(event) =>
                        updateWindowsDraft({ expediteStartsAt: event.currentTarget.value })
                      }
                    />
                  </Field>
                  <Field label="Window ends">
                    <Input
                      type="datetime-local"
                      value={draft().expediteEndsAt}
                      disabled={!writable()}
                      onInput={(event) =>
                        updateWindowsDraft({ expediteEndsAt: event.currentTarget.value })
                      }
                    />
                  </Field>
                </div>
              </div>

              <Show when={target()}>
                {(progress) => (
                  <div class="border-t border-border bg-surface px-4 py-3 text-xs text-muted-foreground">
                    <span class="font-medium text-foreground">Feature target progress. </span>
                    {progress().reached} at or above {progress().targetVersion}
                    {progress().minimumBuild ? ` (build ${progress().minimumBuild})` : ""} ·{" "}
                    {progress().below} below · {progress().unknown} unknown.
                    <Show when={progress().minimumBuild === null}>
                      {" "}
                      Mattrax has no build mapping for this marker, so every device is unknown rather
                      than assumed behind.
                    </Show>
                  </div>
                )}
              </Show>

              <div class="border-t border-border bg-surface px-4 py-3">
                <p class="text-xs leading-relaxed text-muted-foreground">
                  <span class="font-medium text-foreground">What this delivers. </span>
                  {capability().description}
                </p>
                <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                  <span class="font-medium text-foreground">Limitation. </span>
                  {capability().limitation}
                </p>
              </div>

              <div class="flex items-center gap-2 border-t border-border p-4">
                <Button
                  size="sm"
                  disabled={!writable() || saveWindows.isPending}
                  onClick={() => saveWindows.mutate()}
                >
                  Save Windows update policy
                </Button>
                <Show when={saveWindows.error}>
                  <ErrorText error={saveWindows.error} />
                </Show>
              </div>
            </Panel>
          );
        }}
      </Show>

      <QueryError error={windowsPolicy.error} onRetry={() => void windowsPolicy.refetch()} />
    </div>
  );
}
