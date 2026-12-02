import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { Match } from "effect";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import type { EnrollmentQuestionRow } from "@mattrax/enterprise-domain/client";
import { ErrorText, Field, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import QrCode from "~/components/mdm/qr-code";
import { Button } from "@mattrax/ui";
import { Checkbox, Switch } from "@mattrax/ui";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { ChevronDown, Info } from "~/components/ui/app-icons";
import { Input, NativeSelect } from "@mattrax/ui";
import { PasswordInput } from "@mattrax/ui";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type { TenantEnrollmentInfo } from "@mattrax/enterprise-domain/client";
import { optimisticallyUpdateCollection, optimisticUpdate } from "~/lib/optimistic";
import { preloadSettingsPage } from "~/components/settings/preload";
import { queryClient } from "~/lib/query-client";
import { copyToClipboard, toast } from "~/components/toast";
import { ReadOnlyNotice, useCan } from "~/lib/permissions";
import Chip from "~/components/settings/status-chip";
import {
  androidEnrollmentStatus,
  appleEnrollmentStatus,
  windowsEnrollmentStatus,
} from "~/lib/enrollment-settings";
import type { EnrollmentPlatformStatus } from "~/lib/enrollment-settings";
import AppleByodPanel from "~/components/settings/apple-byod-panel";

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId } = args.params;

    // Every panel on this tab paints at once: the enrollment link and platform
    // readiness, then the question builder, pre-registrations and activity log.
    return preloadSettingsPage(args, [
      {
        permission: "enrollment.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.enrollment(tenantId)),
      },
      {
        permission: "enrollment.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.appleByod(tenantId)),
      },
      {
        permission: "management.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.apns(tenantId)),
      },
      {
        permission: "enrollment.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.scepCa(tenantId)),
      },
      {
        permission: "management.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.android(tenantId)),
      },
      {
        permission: "enrollment.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.enrollmentAttempts(tenantId, 20)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.devicePreRegistrations(tenantId)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.attributes(tenantId)),
      },
      {
        permission: "devices.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.enrollmentQuestions(tenantId)),
      },
    ]);
  },
};

export default function EnrollmentSettingsPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("enrollment.write");

  const enrollment = useQuery(() => enterpriseQueries.enrollment(params.tenantId));

  const apns = useQuery(() => enterpriseQueries.apns(params.tenantId));

  const scepCa = useQuery(() => enterpriseQueries.scepCa(params.tenantId));

  const androidEnterprise = useQuery(() => enterpriseQueries.android(params.tenantId));

  const attempts = useQuery(() => enterpriseQueries.enrollmentAttempts(params.tenantId, 20));

  const preRegistrations = useQuery(() =>
    enterpriseQueries.devicePreRegistrations(params.tenantId),
  );

  const attributeDefinitions = useQuery(() => enterpriseQueries.attributes(params.tenantId));

  const enrollmentQuestions = useQuery(() =>
    enterpriseQueries.enrollmentQuestions(params.tenantId),
  );

  const [questionRows, setQuestionRows] = createSignal<
    Array<{ key: string; prompt: string; required: boolean | null }>
  >([]);

  createEffect(
    () => enrollmentQuestions.data,
    (data) => {
      if (!data) return;

      setQuestionRows(
        data.rows.map((row) => ({
          key: row.key,
          prompt: row.label,
          required: row.required,
        })),
      );
    },
  );

  const saveQuestions = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.patchEnrollmentQuestions(params.tenantId, {
        questions: questionRows().map((row, index) => ({
          key: row.key,
          prompt: row.prompt || null,
          required: row.required,
          sortOrder: index,
        })),
      }),
    onMutate: async () => {
      const prompts = new Map(questionRows().map((row) => [row.key, row] as const));

      return optimisticallyUpdateCollection(
        qc,
        enterpriseKeys.enrollmentQuestions(params.tenantId),
        "rows",
        (rows: EnrollmentQuestionRow[]) =>
          rows.map((row): EnrollmentQuestionRow => {
            const question = prompts.get(row.key);

            if (!question) return row;

            // An empty prompt falls back to the attribute's own label, which is
            // what the API stores as `null`.
            return {
              ...row,
              label: question.prompt || row.label,
              // `null` means "inherit the attribute's requirement"; the resolved
              // boolean is unknown until the settled refetch.
              required: question.required ?? row.required,
            };
          }),
      );
    },
    onError: (_error, _variables, restore) => restore?.(),
    onSuccess: () => toast.success("Enrollment questions saved"),
    onSettled: () => {
      // The public enrollment page reads the same questions from `enrollment`.
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.enrollmentQuestions(params.tenantId),
      });
      void qc.invalidateQueries({ queryKey: enterpriseKeys.enrollment(params.tenantId) });
    },
  }));

  const addableQuestions = () =>
    (attributeDefinitions.data?.rows ?? []).filter(
      (definition) => !questionRows().some((row) => row.key === definition.key),
    );

  const [edit, setEdit] = createSignal(false);
  const [code, setCode] = createSignal("");
  const [maxDevices, setMaxDevices] = createSignal(100);
  const [confirmReset, setConfirmReset] = createSignal(false);
  const [confirmRotateCa, setConfirmRotateCa] = createSignal(false);
  const [showCaImport, setShowCaImport] = createSignal(false);
  const [caCertificatePem, setCaCertificatePem] = createSignal("");
  const [caPrivateKeyPem, setCaPrivateKeyPem] = createSignal("");
  const [apple, setApple] = createSignal(false);
  const [windows, setWindows] = createSignal(false);
  const [android, setAndroid] = createSignal(false);
  const [access, setAccess] = createSignal<"open" | "account" | "directory">("open");
  const [directoryEnabled, setDirectoryEnabled] = createSignal(true);

  createEffect(
    () => ({ data: enrollment.data, edit: edit() }),
    ({ data, edit }) => {
      if (!data || edit) return;
      setCode(data.code ?? "");
      setMaxDevices(data.maxDevices);
      setApple(data.enabledApple);
      setWindows(data.enabledWindows);
      setAndroid(data.enabledAndroid);
      setAccess(data.enrollmentAccess);
      setDirectoryEnabled(data.directoryEnrollmentEnabled);
    },
  );

  const enabled = () => apple() || windows() || android();

  // One status per platform. A row owns both the switch and the readiness it
  // implies, so APNs or Android Enterprise state is never repeated elsewhere.
  const appleStatus = () =>
    appleEnrollmentStatus({
      enabled: apple(),
      apns: apns.data,
      apnsFailed: apns.isError,
    });

  const windowsStatus = () => windowsEnrollmentStatus({ enabled: windows() });

  const androidStatus = () =>
    androidEnrollmentStatus({
      enabled: android(),
      enrollment: enrollment.data,
      enrollmentFailed: enrollment.isError,
      androidEnterprise: androidEnterprise.data,
    });

  /** Directory sign-in needs both an enabled IdP and the admin's permission. */
  const directoryConfigured = () => enrollment.data?.directoryProviderConfigured === true;
  const directoryAvailable = () => directoryConfigured() && directoryEnabled();

  const accessOptions = [
    {
      value: "open",
      title: "Open self-service",
      description:
        "Anyone with the enrollment link can start. Add an enrollment password for a shared secret.",
    },
    {
      value: "account",
      title: "Mattrax account",
      description:
        "The person must be signed in to a Mattrax account that is a member of this organization.",
    },
    {
      value: "directory",
      title: "Directory account",
      description:
        "The person must be signed in to an account linked to this organization's directory.",
    },
  ] as const;

  const chooseAccess = (value: "open" | "account" | "directory") => {
    if (value === "directory" && !directoryAvailable()) return;
    setAccess(value);
  };

  createEffect(
    () => writable(),
    (allowed) => {
      if (!allowed) setEdit(false);
    },
  );

  const url = () =>
    enrollment.data
      ? `${globalThis.location?.origin ?? ""}/enroll/${enrollment.data.id}`
      : "Loading…";

  const invalidate = () =>
    qc.invalidateQueries({ queryKey: enterpriseKeys.enrollment(params.tenantId) });

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => {
      if (maxDevices() < 0) throw new Error("Enter a maximum device count, or 0 for unlimited.");

      return enterprise.patchTenantEnrollment(params.tenantId, {
        code: code() || null,
        enrollmentAccess: access(),
        directoryEnrollmentEnabled: directoryEnabled(),
        maxDevices: maxDevices(),
        enabledApple: apple(),
        enabledWindows: windows(),
        enabledAndroid: android(),
      });
    },
    onMutate: async () => {
      if (maxDevices() < 0) return;

      return optimisticUpdate<TenantEnrollmentInfo>(
        qc,
        enterpriseKeys.enrollment(params.tenantId),
        (current) => ({
          ...current,
          code: code() || null,
          enrollmentAccess: access(),
          directoryEnrollmentEnabled: directoryEnabled(),
          maxDevices: maxDevices(),
          enabledApple: apple(),
          enabledWindows: windows(),
          enabledAndroid: android(),
        }),
      );
    },
    onSuccess: () => setEdit(false),
    onError: (_error, _variables, restore) => restore?.(),
    onSettled: () => void invalidate(),
  }));

  const reset = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.resetTenantEnrollment(params.tenantId),
    onSuccess: async () => {
      setConfirmReset(false);
      await invalidate();
    },
  }));

  const invalidateScep = () =>
    qc.invalidateQueries({ queryKey: enterpriseKeys.scepCa(params.tenantId) });

  const rotateCa = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.rotateTenantScepCa(params.tenantId),
    onSuccess: async () => {
      setConfirmRotateCa(false);
      await invalidateScep();
    },
  }));

  const importCa = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.importTenantScepCa(params.tenantId, {
        certificatePem: caCertificatePem(),
        privateKeyPem: caPrivateKeyPem(),
      }),
    onSuccess: async () => {
      setShowCaImport(false);
      setCaCertificatePem("");
      setCaPrivateKeyPem("");
      await invalidateScep();
    },
  }));

  return (
    <div class="grid gap-5 xl:grid-cols-2">
      <QueryError
        class="xl:col-span-2"
        error={enrollment.error ?? apns.error ?? scepCa.error ?? preRegistrations.error}
        onRetry={() => {
          void enrollment.refetch();
          void apns.refetch();
          void scepCa.refetch();
          void preRegistrations.refetch();
        }}
      />

      <Panel
        class="xl:col-span-2"
        title="Enrollment link"
        description="Open this URL on a device to enroll it. If an enrollment password is set, share it separately."
      >
        <div class="flex flex-col gap-2 sm:flex-row">
          <Input
            readonly
            aria-label="Device enrollment URL"
            value={url()}
            onClick={(e) => e.currentTarget.select()}
            class="min-w-0 flex-1"
          />
          <div class="flex shrink-0 gap-2">
            <Button
              variant="outline"
              class="flex-1 sm:flex-none"
              onClick={() => void copyToClipboard(url(), "Enrollment URL")}
              disabled={!enrollment.data}
            >
              Copy
            </Button>
            <Button
              as="a"
              href={url()}
              target="_blank"
              variant="outline"
              class="flex-1 sm:flex-none"
            >
              Open
            </Button>
          </div>
        </div>

        <div class="mt-4 flex flex-col items-start gap-4 rounded-lg border border-border bg-surface p-3 sm:flex-row sm:items-center">
          <Show when={enrollment.data}>
            <QrCode
              value={url()}
              label="QR code for the enrollment link"
              size={132}
              class="shrink-0 rounded-lg bg-card p-2"
            />
          </Show>
          <p class="max-w-sm text-xs leading-relaxed text-muted-foreground">
            Scan this code with a phone or tablet to open the enrollment page. It contains the link
            only; share the enrollment password separately.
          </p>
        </div>
      </Panel>

      <Show when={windows() && enrollment.data?.windowsDiscoveryUrl}>
        <Panel
          class="xl:col-span-2"
          title="Windows enrollment URL"
          description='Use this URL in the Windows provisioning package or the "Access work or school" setup screen.'
        >
          <div class="flex flex-col gap-2 sm:flex-row">
            <Input
              readonly
              aria-label="Windows enrollment discovery URL"
              value={enrollment.data?.windowsDiscoveryUrl ?? ""}
              onClick={(e) => e.currentTarget.select()}
              class="min-w-0 flex-1"
            />
            <Button
              variant="outline"
              class="shrink-0"
              onClick={() =>
                void copyToClipboard(
                  enrollment.data?.windowsDiscoveryUrl ?? "",
                  "Windows enrollment URL",
                )
              }
            >
              Copy
            </Button>
          </div>
          <p class="mt-2 text-xs leading-relaxed text-muted-foreground">
            It identifies this tenant and expires; reopen this page for a fresh link.
            <Show when={enrollment.data?.windowsDiscoveryExpiresAt}>
              {(expiresAt) => (
                <>
                  {" This link expires "}
                  <TimeHoverCard
                    label="Discovery link expires"
                    value={expiresAt()}
                    display="local"
                    class="inline w-auto"
                  />
                  .
                </>
              )}
            </Show>
          </p>
        </Panel>
      </Show>

      <Panel title="Enrollment settings">
        <fieldset disabled={!edit()} class="divide-y divide-border disabled:opacity-70">
          <ToggleRow
            checked={enabled()}
            onChange={(value) => {
              setApple(value);
              setWindows(value);

              if (!value) setAndroid(false);
            }}
            title="Enable device enrollment"
            description="Disabling enrollment prevents new devices from enrolling."
          />
          <ToggleRow
            checked={apple()}
            onChange={setApple}
            title="Apple"
            description={
              apple() && apns.data && !apns.data.configured
                ? "Devices can enroll, but commands and policy updates won't reach them until APNs is connected."
                : "iPhone, iPad and Mac."
            }
            status={appleStatus()}
            action={
              apple() && apns.data && !apns.data.configured
                ? {
                    href: `/t/${params.tenantId}/settings/management/apple`,
                    label: "Set up push notifications",
                  }
                : undefined
            }
          />
          <ToggleRow
            checked={windows()}
            onChange={setWindows}
            title="Windows"
            description="PCs set up through Autopilot or work or school."
            status={windowsStatus()}
          />
          <ToggleRow
            checked={android()}
            onChange={setAndroid}
            title="Android"
            description="Phones and tablets provisioned with a one-time Google token or QR code."
            status={androidStatus()}
            action={
              android() && enrollment.data && !enrollment.data.androidAvailable
                ? {
                    href: `/t/${params.tenantId}/settings/management/android`,
                    label: "Finish Android setup",
                  }
                : undefined
            }
          />
        </fieldset>

        <div class="mt-5 border-t border-border pt-4">
          <p class="text-xs font-medium text-foreground">Who can enroll</p>
          <p class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
            Choose how a person proves they may enroll a device. This applies to the enrollment page
            for every platform, including the Apple profile download.
          </p>
          <fieldset disabled={!edit()} class="mt-3 grid gap-2 disabled:opacity-70">
            <For each={accessOptions}>
              {(option) => {
                const unavailable = () => option.value === "directory" && !directoryAvailable();

                return (
                  <label
                    class="flex cursor-pointer items-start gap-3 rounded-lg border border-border bg-surface p-3 transition-colors has-[:checked]:border-brand has-[:checked]:bg-brand/5 aria-disabled:cursor-not-allowed aria-disabled:opacity-60"
                    aria-disabled={unavailable() ? "true" : undefined}
                  >
                    <Input
                      type="radio"
                      name="enrollment-access"
                      class="mt-0.5"
                      checked={access() === option.value}
                      disabled={unavailable()}
                      onChange={() => chooseAccess(option.value)}
                    />
                    <span class="min-w-0">
                      <span class="block text-xs font-medium text-foreground">{option.title}</span>
                      <span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
                        {option.description}
                      </span>
                      <Show when={option.value === "directory" && !directoryConfigured()}>
                        <span class="mt-1 block text-xs leading-relaxed text-muted-foreground">
                          Connect Microsoft Entra single sign-on in Identity settings first.
                        </span>
                      </Show>
                    </span>
                  </label>
                );
              }}
            </For>

            <div class="divide-y divide-border rounded-lg border border-border bg-surface px-3">
              <ToggleRow
                checked={directoryEnabled()}
                onChange={(value) => {
                  setDirectoryEnabled(value);

                  // Turning the provider off must not leave a tenant on a mode
                  // that can no longer be satisfied. The API also falls back to
                  // requiring a Mattrax account, so a stale row stays closed.
                  if (!value && access() === "directory") setAccess("account");
                }}
                title="Allow directory provider enrollment"
                description={
                  directoryConfigured()
                    ? "Accounts linked to this organization's directory may enroll. Turn this off to require a Mattrax account member instead."
                    : "Requires an enabled Entra identity provider. Without one, directory enrollment is unavailable."
                }
              />
            </div>
          </fieldset>

          <Show when={access() === "account"}>
            <p class="mt-3 flex items-start gap-2 rounded-lg border border-border bg-surface p-3 text-xs leading-relaxed text-muted-foreground">
              <Info class="mt-px size-3.5 shrink-0" />
              <span>
                Enrollment requires a signed-in account by default. Confirm this is right for this
                organization, or choose open self-service or directory accounts above.
              </span>
            </p>
          </Show>

          <Show when={access() === "open"}>
            <p class="mt-3 flex items-start gap-2 rounded-lg border border-border bg-surface p-3 text-xs leading-relaxed text-muted-foreground">
              <Info class="mt-px size-3.5 shrink-0" />
              <span>
                The link is the only requirement. Set an enrollment password if the link may be
                shared beyond the people who should enroll.
              </span>
            </p>
          </Show>
        </div>

        <p class="mt-4 flex items-start gap-2 rounded-lg border border-border bg-surface p-3 text-xs leading-relaxed text-muted-foreground">
          <Info class="mt-px size-3.5 shrink-0" />
          <span>
            Asset tags are set from a device's detail page, or supplied ahead of time with a CSV
            pre-registration import on the Devices page.
          </span>
        </p>

        <div class="mt-4 grid gap-4 sm:grid-cols-2">
          <Field
            label="Enrollment password"
            hint="At least 8 characters. Leave blank for no additional shared password."
          >
            <PasswordInput
              value={code()}
              onInput={(e) => setCode(e.currentTarget.value)}
              placeholder="Optional password"
            />
          </Field>
          <Field label="Maximum devices" hint="Set to 0 for unlimited.">
            <Input
              type="number"
              min="0"
              value={maxDevices() < 0 ? "" : String(maxDevices())}
              onInput={(e) => {
                const raw = e.currentTarget.value;

                // Keep an empty field empty instead of collapsing it to the
                // very different "0 = unlimited" value.
                setMaxDevices(raw === "" ? -1 : Math.max(0, Math.floor(Number(raw) || 0)));
              }}
            />
          </Field>
        </div>

        <ErrorText error={save.error || reset.error} />

        <div class="mt-4 flex flex-wrap gap-2 border-t border-border pt-4">
          <Show
            when={writable()}
            fallback={
              <ReadOnlyNotice>
                Your role can view enrollment settings but not change them.
              </ReadOnlyNotice>
            }
          >
            <Button
              onClick={() => (edit() ? save.mutate() : setEdit(true))}
              disabled={save.isPending}
            >
              {edit() ? (save.isPending ? "Saving…" : "Save") : "Edit settings"}
            </Button>
            <Button
              variant="destructive"
              onClick={() => setConfirmReset(true)}
              disabled={reset.isPending}
            >
              Reset enrollment URL
            </Button>
          </Show>
        </div>
      </Panel>

      <AppleByodPanel tenantId={params.tenantId ?? ""} canWrite={writable()} />

      <Panel
        class="xl:col-span-2"
        title="Advanced"
        description="Certificate identity for enrolled devices. Most organizations can leave this as generated."
      >
        <details class="group">
          <summary class="flex cursor-pointer list-none items-center gap-2 rounded-xs text-xs font-medium text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
            <span class="disclosure-chevron inline-flex text-muted-foreground">
              <ChevronDown class="size-3.5 shrink-0" />
            </span>
            SCEP identity
          </summary>
          <div class="mt-4 space-y-4">
            <p class="text-xs leading-relaxed text-muted-foreground">
              Each tenant has its own CA. Devices receive their management identity from it, and the
              enrollment profile is signed with it.
            </p>
            <div class="divide-y divide-border">
              <ReadinessRow
                label="Tenant CA"
                value={scepCa.data?.configured ? "Created" : "Generated on first use"}
                active={!!scepCa.data?.configured}
              />
              <ReadinessRow
                label="Profile signature"
                value={scepCa.data?.configured ? "Signed" : "Signs on first download"}
                active={!!scepCa.data?.configured}
              />
            </div>

            <Show when={scepCa.data?.configured}>
              <dl class="mt-4 grid gap-3 rounded-lg border border-border bg-surface p-3 text-xs sm:grid-cols-2">
                <div class="min-w-0">
                  <dt class="text-muted-foreground">CA certificate</dt>
                  <dd class="mt-0.5 truncate font-medium text-foreground">
                    {scepCa.data?.commonName ?? "Mattrax SCEP CA"}
                  </dd>
                </div>
                <div class="min-w-0">
                  <dt class="text-muted-foreground">Source</dt>
                  <dd class="mt-0.5 font-medium capitalize text-foreground">
                    {scepCa.data?.source ?? "generated"}
                  </dd>
                </div>
                <div class="min-w-0 sm:col-span-2">
                  <dt class="text-muted-foreground">SHA-256 fingerprint</dt>
                  <dd class="mt-0.5 break-all font-mono text-xs text-foreground">
                    {scepCa.data?.fingerprintSha256}
                  </dd>
                </div>
                <div class="min-w-0">
                  <dt class="text-muted-foreground">Expires</dt>
                  <dd class="mt-0.5 text-foreground">
                    <TimeHoverCard
                      label="SCEP CA expires"
                      value={scepCa.data?.notAfter}
                      display="local"
                      fallback="Unknown"
                      class="w-auto"
                    />
                  </dd>
                </div>
                <div class="min-w-0">
                  <dt class="text-muted-foreground">Last rotated</dt>
                  <dd class="mt-0.5 text-foreground">
                    <TimeHoverCard
                      label="SCEP CA last rotated"
                      value={scepCa.data?.rotatedAt}
                      display="local"
                      fallback="Never"
                      class="w-auto"
                    />
                  </dd>
                </div>
                <div class="min-w-0">
                  <dt class="text-muted-foreground">Rotation</dt>
                  <dd class="mt-0.5 text-foreground">
                    {scepCa.data?.rotationDue ? (
                      "Due now"
                    ) : scepCa.data?.rotationDueAt ? (
                      <>
                        Automatic from{" "}
                        <TimeHoverCard
                          label="SCEP CA rotation due"
                          value={scepCa.data.rotationDueAt}
                          display="local"
                          class="inline w-auto"
                        />
                      </>
                    ) : (
                      "Not scheduled"
                    )}
                  </dd>
                </div>
                <div class="min-w-0">
                  <dt class="text-muted-foreground">Predecessor CAs still trusted</dt>
                  <dd class="mt-0.5 text-foreground">
                    {scepCa.data?.retiring?.length ?? 0}
                    {scepCa.data?.untrustedIdentities
                      ? ` · ${scepCa.data.untrustedIdentities} identities untrusted`
                      : ""}
                  </dd>
                </div>
              </dl>
            </Show>

            <div class="mt-4 flex flex-col gap-2 sm:flex-row">
              <Input
                readonly
                aria-label="Tenant SCEP URL"
                value={scepCa.data?.scepUrl ?? ""}
                onClick={(e) => e.currentTarget.select()}
                class="min-w-0 flex-1"
              />
              <Button
                variant="outline"
                class="shrink-0"
                onClick={() => void copyToClipboard(scepCa.data?.scepUrl ?? "", "SCEP URL")}
                disabled={!scepCa.data?.scepUrl}
              >
                Copy
              </Button>
            </div>

            <Show when={showCaImport()}>
              <div class="mt-4 space-y-3 border-t border-border pt-4">
                <Field
                  label="CA certificate"
                  hint="PEM encoded. The CA must permit certificate signing."
                >
                  <textarea
                    class="min-h-24 w-full rounded-lg border border-input bg-surface p-3 font-mono text-base text-foreground outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50 sm:text-xs"
                    aria-label="SCEP CA certificate PEM"
                    placeholder="-----BEGIN CERTIFICATE-----"
                    value={caCertificatePem()}
                    onInput={(event) => setCaCertificatePem(event.currentTarget.value)}
                  />
                </Field>
                <Field
                  label="CA private key"
                  hint="Unencrypted PKCS#8 PEM. It is sealed with the deployment secret before storage."
                >
                  <textarea
                    class="min-h-24 w-full rounded-lg border border-input bg-surface p-3 font-mono text-base text-foreground outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50 sm:text-xs"
                    aria-label="SCEP CA private key PEM"
                    placeholder="-----BEGIN PRIVATE KEY-----"
                    value={caPrivateKeyPem()}
                    onInput={(event) => setCaPrivateKeyPem(event.currentTarget.value)}
                  />
                </Field>
                <p class="text-xs leading-relaxed text-muted-foreground">
                  Importing a CA replaces the current one and revokes existing device identities.
                  Devices must enroll again.
                </p>
              </div>
            </Show>

            <ErrorText error={rotateCa.error || importCa.error} />

            <div class="mt-4 flex flex-wrap gap-2 border-t border-border pt-4">
              <Show
                when={writable()}
                fallback={
                  <ReadOnlyNotice>
                    Your role can view the SCEP identity but not rotate or import it.
                  </ReadOnlyNotice>
                }
              >
                <Show when={showCaImport()}>
                  <Button onClick={() => importCa.mutate()} disabled={importCa.isPending}>
                    {importCa.isPending ? "Importing…" : "Import CA"}
                  </Button>
                  <Button variant="ghost" onClick={() => setShowCaImport(false)}>
                    Cancel
                  </Button>
                </Show>
                <Show when={!showCaImport()}>
                  <Button
                    variant="outline"
                    onClick={() => setShowCaImport(true)}
                    disabled={importCa.isPending}
                  >
                    {scepCa.data?.configured ? "Use a custom CA" : "Upload a CA"}
                  </Button>
                  <Show when={scepCa.data?.configured}>
                    <Button
                      variant="destructive"
                      onClick={() => setConfirmRotateCa(true)}
                      disabled={rotateCa.isPending}
                    >
                      Rotate CA
                    </Button>
                  </Show>
                </Show>
              </Show>
            </div>
          </div>
        </details>
      </Panel>

      <Panel
        class="xl:col-span-2"
        title="Enrollment questions"
        description="Ask for device attributes while someone enrolls. Answers are validated and written to the device when it first checks in."
        actions={
          <Show when={writable() && questionRows().length > 0}>
            <Button
              size="sm"
              disabled={saveQuestions.isPending}
              onClick={() => saveQuestions.mutate()}
            >
              {saveQuestions.isPending ? "Saving…" : "Save questions"}
            </Button>
          </Show>
        }
        flush
      >
        <div class="space-y-3 px-4 py-4 sm:px-5">
          <Show
            when={questionRows().length > 0}
            fallback={
              <p class="text-xs text-muted-foreground">
                {attributeDefinitions.isPending
                  ? "Loading attributes…"
                  : "No custom questions. Add a registered attribute to ask for it during enrollment."}
              </p>
            }
          >
            <ul class="divide-y divide-border rounded-lg border border-border">
              <For each={questionRows()}>
                {(row, index) => (
                  <li class="grid gap-2 px-3 py-2.5 sm:grid-cols-3 sm:items-center">
                    <div class="min-w-0">
                      <p class="font-mono text-xs text-muted-foreground">{row.key}</p>
                      <Input
                        class="mt-1 h-8"
                        disabled={!writable()}
                        value={row.prompt}
                        placeholder="Question shown at enrollment"
                        onInput={(event) =>
                          setQuestionRows(
                            questionRows().map((candidate, position) =>
                              position === index()
                                ? { ...candidate, prompt: event.currentTarget.value }
                                : candidate,
                            ),
                          )
                        }
                      />
                    </div>
                    <label class="flex items-center gap-2 text-xs">
                      <Checkbox
                        disabled={!writable()}
                        checked={row.required === true}
                        onCheckedChange={(checked) =>
                          setQuestionRows(
                            questionRows().map((candidate, position) =>
                              position === index()
                                ? { ...candidate, required: checked === true }
                                : candidate,
                            ),
                          )
                        }
                      />
                      Required
                    </label>
                    <Show when={writable()}>
                      <Button
                        variant="ghost"
                        size="xs"
                        class="justify-self-start sm:justify-self-end"
                        onClick={() =>
                          setQuestionRows(
                            questionRows().filter((_, position) => position !== index()),
                          )
                        }
                      >
                        <span class="text-destructive">Remove</span>
                      </Button>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </Show>

          <Show when={writable() && addableQuestions().length > 0}>
            <div class="flex flex-wrap items-center gap-2">
              <NativeSelect
                class="w-auto min-w-48"
                aria-label="Add an enrollment question"
                value=""
                onChange={(event) => {
                  const key = event.currentTarget.value;

                  if (!key) return;

                  const definition = (attributeDefinitions.data?.rows ?? []).find(
                    (candidate) => candidate.key === key,
                  );

                  if (!definition) return;
                  setQuestionRows([
                    ...questionRows(),
                    {
                      key,
                      prompt: definition.label,
                      required: definition.required,
                    },
                  ]);
                  event.currentTarget.value = "";
                }}
              >
                <option value="">Add attribute…</option>
                <For each={addableQuestions()}>
                  {(definition) => (
                    <option value={definition.key}>
                      {definition.label} ({definition.key})
                    </option>
                  )}
                </For>
              </NativeSelect>
              <Button
                as="a"
                variant="outline"
                size="sm"
                href={`/t/${params.tenantId}/settings/attributes`}
              >
                Manage attributes
              </Button>
            </div>
          </Show>
          <ErrorText error={saveQuestions.error} />
        </div>
      </Panel>

      <Panel
        class="xl:col-span-2"
        title="Pre-registered devices"
        description="Devices imported by serial before enrollment. Name, asset tag, notes and group are applied automatically when the device checks in."
        actions={
          <Show when={can("devices.write")}>
            <Button
              as="a"
              href={`/t/${params.tenantId}/devices?import=1`}
              variant="outline"
              size="sm"
            >
              Import CSV
            </Button>
          </Show>
        }
        flush
      >
        <Show
          when={(preRegistrations.data?.rows.length ?? 0) > 0}
          fallback={
            <p class="px-4 py-6 text-xs text-muted-foreground sm:px-5">
              {preRegistrations.isPending
                ? "Loading pre-registrations…"
                : "No devices are pre-registered yet."}
            </p>
          }
        >
          <ul class="divide-y divide-border">
            <For each={preRegistrations.data?.rows.slice(0, 5) ?? []}>
              {(row) => (
                <li class="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5 text-xs sm:px-5">
                  <span class="font-medium text-foreground">{row.serial}</span>
                  <span class="text-muted-foreground">{row.name ?? "Unnamed"}</span>
                  <Show when={row.assetTag}>
                    <span class="text-xs text-muted-foreground">Asset: {row.assetTag}</span>
                  </Show>
                  <Show when={row.groupName}>
                    <span class="text-xs text-muted-foreground">Group: {row.groupName}</span>
                  </Show>
                  <Chip
                    tone={row.consumedDeviceId ? "success" : "neutral"}
                    class="ml-auto shrink-0"
                  >
                    {row.consumedDeviceId ? "Applied" : "Pending"}
                  </Chip>
                </li>
              )}
            </For>
          </ul>
          <Show when={(preRegistrations.data?.rows.length ?? 0) > 5}>
            <p class="border-t border-border px-4 py-2.5 text-xs text-muted-foreground sm:px-5">
              Showing 5 of {preRegistrations.data?.rows.length} pre-registrations. Import more or
              manage devices from the Devices page.
            </p>
          </Show>
        </Show>
      </Panel>

      <Panel
        class="xl:col-span-2"
        title="Enrollment activity"
        description="Recent visits to this tenant's enrollment link. Retained for 30 days."
        actions={
          <Button
            variant="ghost"
            size="sm"
            onClick={() => void attempts.refetch()}
            disabled={attempts.isFetching}
          >
            Refresh
          </Button>
        }
        flush
      >
        <Show
          when={(attempts.data?.attempts.length ?? 0) > 0}
          fallback={
            <p class="px-4 py-6 text-xs text-muted-foreground sm:px-5">
              {attempts.isPending
                ? "Loading enrollment activity…"
                : "No enrollment attempts recorded yet."}
            </p>
          }
        >
          <ul class="divide-y divide-border">
            <For each={attempts.data?.attempts ?? []}>
              {(attempt) => (
                <li class="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5 text-xs sm:px-5">
                  <Chip tone={outcomeTone(attempt.outcome)} class="shrink-0">
                    {outcomeLabel(attempt.outcome)}
                  </Chip>
                  <span class="font-medium text-foreground">{platformLabel(attempt.platform)}</span>
                  <span class="min-w-0 break-words text-muted-foreground">
                    {attempt.detail ?? "—"}
                  </span>
                  <TimeHoverCard
                    label="Enrollment attempt"
                    value={attempt.createdAt}
                    display="local"
                    focusable={false}
                    class="ml-auto w-auto whitespace-nowrap text-xs text-muted-foreground"
                  />
                </li>
              )}
            </For>
          </ul>
        </Show>
        <div class="px-4 pb-4 sm:px-5">
          <ErrorText error={attempts.error} />
        </div>
      </Panel>

      <ConfirmDialog
        open={confirmRotateCa()}
        onOpenChange={setConfirmRotateCa}
        title="Rotate the tenant SCEP CA?"
        description="A new CA starts signing new and renewed identities. The previous CA stays a trust anchor until it expires, so enrolled devices keep checking in and renew without enrolling again. Other tenants are not affected."
        confirmLabel="Rotate CA"
        pending={rotateCa.isPending}
        onConfirm={() => rotateCa.mutate()}
      />

      <ConfirmDialog
        open={confirmReset()}
        onOpenChange={setConfirmReset}
        title="Reset the enrollment URL?"
        description="Every existing enrollment link, QR code and pre-registration code stops working immediately. Devices already enrolled stay enrolled."
        confirmLabel="Reset enrollment URL"
        destructive
        pending={reset.isPending}
        onConfirm={() => reset.mutate()}
      />
    </div>
  );
}

const outcomeLabels = new Map<string, string>([
  ["ok", "Success"],
  ["unauthorized", "Not authorized"],
  ["reauth_required", "Verification required"],
  ["bad_code", "Bad password"],
  ["disabled", "Disabled"],
  ["limit", "Device limit"],
  ["no_apns", "APNs missing"],
  ["scep_error", "SCEP error"],
  ["other", "Other"],
]);

const outcomeTone = (outcome: string) =>
  Match.value(outcome).pipe(
    Match.when("ok", () => "success" as const),
    Match.when("unauthorized", () => "warning" as const),
    Match.when("reauth_required", () => "warning" as const),
    Match.when("bad_code", () => "warning" as const),
    Match.when("disabled", () => "neutral" as const),
    Match.when("limit", () => "warning" as const),
    Match.when("no_apns", () => "danger" as const),
    Match.when("scep_error", () => "danger" as const),
    Match.orElse(() => "neutral" as const),
  );

const outcomeLabel = (outcome: string) => outcomeLabels.get(outcome) ?? outcome;

const platformLabel = (platform: string) =>
  Match.value(platform).pipe(
    Match.when("apple", () => "Apple"),
    Match.when("win", () => "Windows"),
    Match.when("android", () => "Android"),
    Match.orElse(() => "Unknown device"),
  );

function ReadinessRow(props: { label: string; value: string; active: boolean }) {
  return (
    <div class="flex items-center justify-between gap-4 py-3 first:pt-0 last:pb-0">
      <span class="text-xs text-foreground">{props.label}</span>
      <Chip tone={props.active ? "success" : "neutral"}>{props.value}</Chip>
    </div>
  );
}

function ToggleRow(props: {
  checked: boolean;
  onChange: (value: boolean) => void;
  title: string;
  description?: string;
  status?: EnrollmentPlatformStatus;
  action?: { href: string; label: string };
}) {
  return (
    <label class="flex cursor-pointer items-start justify-between gap-4 py-3.5 first:pt-0 last:pb-0">
      <span class="min-w-0">
        <span class="flex flex-wrap items-center gap-2">
          <span class="text-xs font-medium text-foreground">{props.title}</span>
          <Show when={props.status}>
            {(status) => <Chip tone={status().tone}>{status().label}</Chip>}
          </Show>
        </span>
        <Show when={props.description}>
          <span class="mt-0.5 block text-xs leading-relaxed text-muted-foreground">
            {props.description}
          </span>
        </Show>
        <Show when={props.action}>
          {(action) => (
            <a
              href={action().href}
              class="mt-1 inline-flex text-xs font-medium text-foreground underline decoration-border-strong underline-offset-2 transition-colors hover:text-brand"
            >
              {action().label}
            </a>
          )}
        </Show>
      </span>
      <Switch
        class="mt-0.5"
        checked={props.checked}
        onCheckedChange={(checked) => props.onChange(checked === true)}
        aria-label={props.title}
      />
    </label>
  );
}
