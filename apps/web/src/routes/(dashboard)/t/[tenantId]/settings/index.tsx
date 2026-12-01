import { useLocation, useParams } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { useMutation, useQueryClient } from "@tanstack/solid-query";
import { Match } from "effect";
import { createEffect, createSignal, lazy, Loading, onSettled, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { DEFAULT_BRAND_COLOR, normalizeBrandColor } from "@mattrax/enterprise-domain/client";
import { ErrorText, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import { Button } from "@mattrax/ui";
import { Checkbox } from "@mattrax/ui";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@mattrax/ui";
import { TriangleAlert } from "~/components/ui/app-icons";
import CopyValue from "~/components/ui/copy-value";
import { Input } from "@mattrax/ui";
import { flagOf, regionName } from "~/components/region-label";
import { LOGO_UPLOAD_MAX_BYTES, readLogoDataUrl } from "~/lib/logo-upload";
import { deleteTenantConfirmationMatches } from "~/lib/tenant-deletion";
import { useTenantProfileDraft } from "~/components/settings/tenant-profile-draft";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";

/**
 * The globe (d3-geo plus the world geometry) is only needed after the
 * operator reaches the region field. Keep its chunk out of the settings entry
 * and show a matching, interactive trigger until the chunk is warm.
 */
const LazyRegionPicker = lazy(() => import("~/components/region-picker"));

function RegionPickerFallback(props: {
  value: string;
  disabled?: boolean;
  onActivate?: () => void;
}) {
  return (
    <Button
      type="button"
      variant="outline"
      size="lg"
      class="w-full justify-start"
      disabled={props.disabled}
      onClick={() => props.onActivate?.()}
    >
      <Show
        when={props.value}
        fallback={
          <span class="min-w-0 flex-1 truncate text-muted-foreground">Use default (US)</span>
        }
      >
        <span class="shrink-0 text-sm leading-none">{flagOf(props.value)}</span>
        <span class="min-w-0 flex-1 truncate">{regionName(props.value)}</span>
        <span class="shrink-0 font-mono text-xs text-muted-foreground">
          {props.value.toUpperCase()}
        </span>
      </Show>
      <span class="ml-auto size-3.5 shrink-0 text-muted-foreground" aria-hidden="true">
        ▾
      </span>
    </Button>
  );
}

export default function GeneralSettingsPage() {
  const params = useParams();
  const location = useLocation();
  const navigate = useNavigate();

  // Import used to live here as `#restore`; keep old bookmarks working.
  createEffect(
    () => location.hash,
    (hash) => {
      if (hash === "#restore")
        navigate(`/t/${params.tenantId}/settings/migration/export#restore`, { replace: true });
    },
  );
  const qc = useQueryClient();
  const { can } = useCan();
  const draft = useTenantProfileDraft();
  const {
    name,
    setName,
    slug,
    setSlug,
    displayName,
    setDisplayName,
    logo,
    setLogo,
    supportEmail,
    setSupportEmail,
    brandColor,
    setBrandColor,
    appStoreRegion,
    setAppStoreRegion,
    autoUnlink,
    setAutoUnlink,
    applicationUsageEnabled,
    setApplicationUsageEnabled,
    applicationUsageRetentionDays,
    setApplicationUsageRetentionDays,
    appleWatchEnrollmentEnabled,
    setAppleWatchEnrollmentEnabled,
    brandingErrors,
    tenant,
  } = draft;
  const canWrite = draft.canWrite;
  const canDelete = () => can("tenant.delete");

  const [confirm, setConfirm] = createSignal("");
  const [deleteOpen, setDeleteOpen] = createSignal(false);
  const [logoUploadError, setLogoUploadError] = createSignal<string | null>(null);
  const [logoUploading, setLogoUploading] = createSignal(false);
  const [regionPickerReady, setRegionPickerReady] = createSignal(false);
  const [regionPickerPending, setRegionPickerPending] = createSignal(false);
  let logoFileInput: HTMLInputElement | undefined;

  const tenantName = () => tenant.data?.name ?? "this tenant";
  const deleteConfirmMatches = () =>
    deleteTenantConfirmationMatches(tenant.data?.name ?? "", confirm());

  // A half-typed confirmation must never survive closing and reopening.
  createEffect(
    () => deleteOpen(),
    (open) => {
      if (open) setConfirm("");
    },
  );

  const uploadLogo = async (file: File | undefined) => {
    if (!file) return;

    setLogoUploadError(null);
    setLogoUploading(true);

    try {
      setLogo(await readLogoDataUrl(file));
    } catch (error) {
      setLogoUploadError(error instanceof Error ? error.message : "Could not read that image.");
    } finally {
      setLogoUploading(false);

      // Re-selecting the same file should still fire the change event.
      if (logoFileInput) logoFileInput.value = "";
    }
  };

  const activateRegionPicker = () => {
    setRegionPickerPending(true);
    setRegionPickerReady(true);
  };

  // Warm the picker chunk after the form has painted. The placeholder stays
  // until the operator clicks, so focus is never moved by a background swap.
  onSettled(() => {
    void import("~/components/region-picker");
  });

  const colorValue = () => normalizeBrandColor(brandColor() || "") ?? DEFAULT_BRAND_COLOR;
  const logoIsUploaded = () => logo().startsWith("data:");

  const del = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteTenant(params.tenantId),
    onSuccess: async (result) => {
      setDeleteResult(result);
      await qc.invalidateQueries({ queryKey: enterpriseKeys.me() });
    },
  }));

  const [deleteResult, setDeleteResult] = createSignal<{
    reclaimed: {
      devices: number;
      contacted: number;
      unreachableDevices: ReadonlyArray<{
        id: string;
        name: string;
        platform: string;
        reason: string;
      }>;
      objects: number;
      subscription: string;
    };
  } | null>(null);

  return (
    <div class="grid gap-5">
      <QueryError error={tenant.error} onRetry={() => void tenant.refetch()} />

      <Panel>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            draft.requestSave();
          }}
        >
          <div class="divide-y divide-border">
            <ReadOnlyRow
              label="Tenant ID"
              hint="Stable identifier used by the API and device enrollment. It never changes, even when the slug does."
            >
              <span class="block break-all font-mono text-xs text-muted-foreground">
                {tenant.data?.id ?? "…"}
              </span>
            </ReadOnlyRow>
            <ReadOnlyRow label="Created" hint="When this tenant was provisioned.">
              <TimeHoverCard
                label="Tenant created"
                value={tenant.data?.createdAt}
                display="local"
                fallback="…"
                class="w-auto text-xs text-muted-foreground"
              />
            </ReadOnlyRow>
            <FieldRow label="Name" hint="Internal tenant name used by the dashboard.">
              <Input
                disabled={!canWrite()}
                value={name()}
                onInput={(e) => setName(e.currentTarget.value)}
                required
              />
            </FieldRow>
            <FieldRow
              label="Slug"
              hint="Used in dashboard URLs, for example /t/your-slug. Changing it rewrites every shared tenant link; old id links redirect to the new URL."
            >
              <Input
                disabled={!canWrite()}
                value={slug()}
                pattern="[a-z0-9\-]+"
                onInput={(e) => setSlug(e.currentTarget.value.toLowerCase())}
                required
              />
            </FieldRow>
            <FieldRow
              label="Display name"
              hint="Shown on the enrollment page, Apple profile and tenant emails. Falls back to the name above."
            >
              <Input
                disabled={!canWrite()}
                value={displayName()}
                placeholder={name() || "Mattrax"}
                onInput={(e) => setDisplayName(e.currentTarget.value)}
              />
              <Show when={brandingErrors().displayName}>
                <span class="mt-1.5 block text-xs text-destructive">
                  {brandingErrors().displayName}
                </span>
              </Show>
            </FieldRow>
            <FieldRow
              label="Logo"
              hint="Upload an image, or use an https URL, an inline data: image URL, or an absolute path. Email resolves paths against this deployment but may not display data URLs."
            >
              <div class="flex items-start gap-2">
                <Show when={logo()}>
                  <img
                    src={logo()}
                    alt="Current tenant logo"
                    class="mt-0.5 size-9 shrink-0 rounded-md border border-border bg-card object-contain p-1"
                  />
                </Show>
                <div class="min-w-0 flex-1">
                  <Show
                    when={logoIsUploaded()}
                    fallback={
                      <Input
                        disabled={!canWrite()}
                        aria-label="Tenant logo URL"
                        value={logo()}
                        placeholder="https://example.com/logo.png"
                        onInput={(e) => setLogo(e.currentTarget.value)}
                      />
                    }
                  >
                    <div class="flex h-9 items-center justify-between gap-2 rounded-md border border-input bg-card px-2.5 text-xs text-muted-foreground">
                      <span>Uploaded image</span>
                      <span class="truncate">Replace it below or remove it</span>
                    </div>
                  </Show>
                  <div class="mt-2 flex flex-wrap items-center gap-2">
                    <input
                      ref={(element) => {
                        logoFileInput = element;
                      }}
                      type="file"
                      class="hidden"
                      disabled={!canWrite()}
                      accept="image/png,image/jpeg,image/gif,image/webp,image/svg+xml"
                      aria-label="Upload tenant logo"
                      onChange={(event) => void uploadLogo(event.currentTarget.files?.[0])}
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      class="min-h-8"
                      disabled={!canWrite() || logoUploading()}
                      onClick={() => logoFileInput?.click()}
                    >
                      {logoUploading()
                        ? "Reading image…"
                        : logoIsUploaded()
                          ? "Replace image"
                          : "Upload image"}
                    </Button>
                    <Show when={logo()}>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        class="min-h-8"
                        disabled={!canWrite()}
                        onClick={() => {
                          setLogo("");
                          setLogoUploadError(null);
                        }}
                      >
                        Remove
                      </Button>
                    </Show>
                    <span class="text-xs text-muted-foreground">
                      PNG, JPEG, GIF, WebP or SVG up to {LOGO_UPLOAD_MAX_BYTES / 1024} KB.
                    </span>
                  </div>
                  <Show when={logoUploadError()}>
                    <span role="alert" class="mt-1.5 block text-xs text-destructive">
                      {logoUploadError()}
                    </span>
                  </Show>
                </div>
              </div>
              <Show when={brandingErrors().logo}>
                <span class="mt-1.5 block text-xs text-destructive">{brandingErrors().logo}</span>
              </Show>
            </FieldRow>
            <FieldRow label="Support email" hint="Shown to people enrolling a device.">
              <Input
                type="email"
                disabled={!canWrite()}
                value={supportEmail()}
                placeholder="Defaults to the tenant owner's email"
                onInput={(e) => setSupportEmail(e.currentTarget.value)}
              />
              <Show when={brandingErrors().supportEmail}>
                <span class="mt-1.5 block text-xs text-destructive">
                  {brandingErrors().supportEmail}
                </span>
              </Show>
            </FieldRow>
            <FieldRow label="Brand colour" hint="Used for accents on the public enrollment page.">
              <div class="flex items-center gap-2">
                <Input
                  type="color"
                  aria-label="Brand colour picker"
                  disabled={!canWrite()}
                  class="w-11 shrink-0 cursor-pointer"
                  value={colorValue()}
                  onInput={(e) => setBrandColor(e.currentTarget.value)}
                />
                <Input
                  aria-label="Brand colour hex value"
                  disabled={!canWrite()}
                  value={brandColor()}
                  placeholder={DEFAULT_BRAND_COLOR}
                  onInput={(e) => setBrandColor(e.currentTarget.value)}
                />
              </div>
              <Show when={brandingErrors().brandColor}>
                <span class="mt-1.5 block text-xs text-destructive">
                  {brandingErrors().brandColor}
                </span>
              </Show>
            </FieldRow>
            <FieldRow
              label="App Store region"
              hint="Storefront used to resolve an App Store ID when a device does not report one. Defaults to the United States."
            >
              <Show
                when={regionPickerReady()}
                fallback={
                  <RegionPickerFallback
                    value={appStoreRegion()}
                    disabled={!canWrite()}
                    onActivate={activateRegionPicker}
                  />
                }
              >
                <Loading
                  fallback={
                    <RegionPickerFallback
                      value={appStoreRegion()}
                      disabled={!canWrite()}
                      onActivate={activateRegionPicker}
                    />
                  }
                >
                  <LazyRegionPicker
                    value={appStoreRegion()}
                    disabled={!canWrite()}
                    onChange={setAppStoreRegion}
                    initialOpen={regionPickerPending()}
                  />
                </Loading>
              </Show>
            </FieldRow>
            <FieldRow
              label="Application usage telemetry"
              hint="When on, enrolled macOS devices report aggregate foreground time per application. No window titles or document names are collected. Turn it off to discard new usage reports; installed inventory and licence comparisons still work."
            >
              <label class="flex items-center gap-2 text-xs text-foreground">
                <Checkbox
                  disabled={!canWrite()}
                  checked={applicationUsageEnabled()}
                  onCheckedChange={(checked) => setApplicationUsageEnabled(checked === true)}
                />
                Collect per-application usage
              </label>
            </FieldRow>
            <FieldRow
              label="Usage retention"
              hint="Days per-application usage is kept before the daily maintenance sweep deletes it. Between 30 and 730 days."
            >
              <Input
                type="number"
                min="30"
                max="730"
                disabled={!canWrite()}
                value={applicationUsageRetentionDays()}
                onInput={(e) =>
                  setApplicationUsageRetentionDays(
                    Math.min(
                      730,
                      Math.max(30, Number.parseInt(e.currentTarget.value || "365", 10) || 365),
                    ),
                  )
                }
              />
            </FieldRow>
            <FieldRow
              label="Apple Watch enrollment"
              hint="Advertise the watch pairing capability in enrollment profiles. Off by default: the same capability makes Managed Apple Account sign-in ask for a MAID token this deployment does not issue. Validate on real hardware before enabling."
            >
              <label class="flex items-center gap-2 text-xs text-foreground">
                <Checkbox
                  disabled={!canWrite()}
                  checked={appleWatchEnrollmentEnabled()}
                  onCheckedChange={(checked) => setAppleWatchEnrollmentEnabled(checked === true)}
                />
                Allow Apple Watch pairing for this tenant
              </label>
            </FieldRow>
            <FieldRow
              label="Unlink unavailable apps"
              hint="When an availability check finds the app in none of its storefronts, remove its assignments automatically. The catalogue row and install history are kept."
            >
              <label class="flex items-center gap-2 text-xs text-foreground">
                <Checkbox
                  disabled={!canWrite()}
                  checked={autoUnlink()}
                  onCheckedChange={(checked) => setAutoUnlink(checked === true)}
                />
                Unlink assignments when every storefront loses the app
              </label>
            </FieldRow>
          </div>
          <Show when={!canWrite()}>
            <ReadOnlyNotice class="mt-3">
              Your role can view these settings but not change them.
            </ReadOnlyNotice>
          </Show>
        </form>
      </Panel>

      <Show when={canDelete()}>
        <Panel
          class="border-destructive/20 bg-destructive/[0.015]"
          header={
            <div class="flex items-center gap-2">
              <span class="inline-flex text-destructive">
                <TriangleAlert class="size-4" />
              </span>
              <h2 class="text-xs font-semibold text-destructive">Danger zone</h2>
            </div>
          }
        >
          <div class="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
            <div class="min-w-0">
              <p class="text-sm font-medium text-foreground">Delete this tenant</p>
              <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                Permanently removes this tenant and everything in it:
              </p>
              <ul class="mt-2 space-y-1 text-xs leading-relaxed text-muted-foreground">
                <li>
                  <strong class="font-medium text-foreground">Devices</strong> are sent their
                  platform's unenroll request. Offline and Windows devices may still need manual
                  removal.
                </li>
                <li>
                  <strong class="font-medium text-foreground">Billing</strong> is cancelled.
                </li>
                <li>
                  <strong class="font-medium text-foreground">Files and backups</strong> are
                  deleted.
                </li>
              </ul>
              <p class="mt-2 text-xs leading-relaxed text-muted-foreground">
                If any step fails the tenant is kept, so you can retry. Only a tenant with one
                administrator can be deleted; remove every other administrator first.
              </p>
              <ErrorText error={del.error} />
            </div>
            <Button variant="destructive" onClick={() => setDeleteOpen(true)}>
              Delete tenant
            </Button>
          </div>
        </Panel>

        <Dialog
          open={deleteOpen()}
          onOpenChange={(open) => {
            setDeleteOpen(open);

            if (!open && deleteResult()) navigate("/dashboard");
          }}
        >
          <DialogContent>
            <DialogHeader>
              <DialogTitle>Delete {tenantName()}?</DialogTitle>
              <DialogDescription>Deleting {tenantName()} is permanent.</DialogDescription>
            </DialogHeader>
            <Show
              when={deleteResult()}
              fallback={
                <>
                  <div class="space-y-2 text-xs leading-relaxed text-muted-foreground">
                    <p>This removes the tenant and everything in it:</p>
                    <ul class="space-y-1">
                      <li>
                        <strong class="font-medium text-foreground">Devices</strong> are sent their
                        platform's unenroll request. Offline and Windows devices may need manual
                        removal.
                      </li>
                      <li>
                        <strong class="font-medium text-foreground">Billing</strong> is cancelled.
                      </li>
                      <li>
                        <strong class="font-medium text-foreground">Files and backups</strong> are
                        deleted.
                      </li>
                    </ul>
                    <p>
                      If any step fails the tenant is kept, so you can retry. Only a tenant with one
                      administrator can be deleted, so remove every other administrator first.
                    </p>
                  </div>
                  <div class="grid gap-1.5 text-xs">
                    <label for="delete-tenant-confirm" class="text-muted-foreground">
                      Type <CopyValue value={tenantName()} label="tenant name" /> to confirm.
                    </label>
                    <Input
                      id="delete-tenant-confirm"
                      value={confirm()}
                      aria-label={"Type " + tenantName() + " to confirm"}
                      autocomplete="off"
                      spellcheck={false}
                      onInput={(e) => setConfirm(e.currentTarget.value)}
                      placeholder={tenantName()}
                    />
                  </div>
                  <ErrorText error={del.error} />
                </>
              }
            >
              {(result) => (
                <div class="space-y-2 rounded-lg border border-border bg-surface p-3 text-sm">
                  <p class="font-medium text-success">Tenant deleted</p>
                  <p class="text-muted-foreground">
                    {result().reclaimed.contacted} of {result().reclaimed.devices} enrolled device
                    {result().reclaimed.devices === 1 ? "" : "s"} contacted,{" "}
                    {result().reclaimed.objects} stored object
                    {result().reclaimed.objects === 1 ? "" : "s"} deleted,{" "}
                    {Match.value(result().reclaimed.subscription).pipe(
                      Match.when("cancelled", () => "subscription cancelled"),
                      Match.when("at_period_end", () => "subscription ends at period end"),
                      Match.orElse(() => "no billing subscription"),
                    )}
                    .
                  </p>
                  <Show when={result().reclaimed.unreachableDevices.length > 0}>
                    <div class="space-y-1">
                      <p class="text-xs font-medium text-destructive">
                        These devices could not be reached and still need manual removal:
                      </p>
                      <ul class="space-y-1 text-xs text-muted-foreground">
                        {result().reclaimed.unreachableDevices.map((device) => (
                          <li>
                            <span class="font-medium text-foreground">{device.name}</span> (
                            {device.platform}) — {device.reason}
                          </li>
                        ))}
                      </ul>
                    </div>
                  </Show>
                </div>
              )}
            </Show>
            <DialogFooter>
              <Show
                when={deleteResult()}
                fallback={
                  <>
                    <Button variant="outline" onClick={() => setDeleteOpen(false)}>
                      Cancel
                    </Button>
                    <Button
                      variant="destructive"
                      disabled={!deleteConfirmMatches() || del.isPending}
                      onClick={() => del.mutate()}
                    >
                      {del.isPending ? "Deleting…" : "Delete tenant"}
                    </Button>
                  </>
                }
              >
                <Button onClick={() => navigate("/dashboard")}>Go to dashboard</Button>
              </Show>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </Show>
    </div>
  );
}

/** A form row in the OpenCode-console style: label and hint on the left, the
 * control pinned to the right on desktop and stacked on narrow screens. */
function ReadOnlyRow(props: { label: string; hint?: string; children: JSX.Element }) {
  return (
    <div class="flex flex-col gap-2 py-4 first:pt-0 last:pb-0 sm:flex-row sm:items-start sm:justify-between sm:gap-8">
      <span class="min-w-0">
        <span class="block text-xs font-medium leading-snug text-foreground">{props.label}</span>
        <Show when={props.hint}>
          <span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
            {props.hint}
          </span>
        </Show>
      </span>
      <span class="w-full min-w-0 sm:w-88 sm:shrink-0">{props.children}</span>
    </div>
  );
}

function FieldRow(props: { label: string; hint?: string; children: JSX.Element }) {
  return (
    <label class="flex flex-col gap-2 py-4 first:pt-0 last:pb-0 sm:flex-row sm:items-start sm:justify-between sm:gap-8 [&_input:not([type=checkbox]):not([type=color])]:h-9">
      <span class="min-w-0">
        <span class="block text-xs font-medium leading-snug text-foreground">{props.label}</span>
        <Show when={props.hint}>
          <span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
            {props.hint}
          </span>
        </Show>
      </span>
      <span class="w-full min-w-0 sm:w-88 sm:shrink-0">{props.children}</span>
    </label>
  );
}
