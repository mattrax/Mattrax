import { useParams } from "@solidjs/router";
import { Option, Schema } from "effect";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { ErrorText, Field, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import { LoadingState } from "@mattrax/ui";
import SetupNotice from "~/components/settings/setup-notice";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { Button } from "@mattrax/ui";
import { Checkbox, CheckboxField } from "@mattrax/ui";
import { Input, NativeSelect } from "@mattrax/ui";
import {
  Boxes,
  CheckCircle2,
  Download,
  MonitorSmartphone,
  RotateCcw,
  ShieldCheck,
  Smartphone,
} from "~/components/ui/app-icons";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type {
  AndroidEnterpriseInfo,
  AppleBusinessManagerInfo,
  AppleSchoolManagerInfo,
  AutopilotDeviceInfo,
  AutopilotProfileInfo,
  VppInfo,
} from "@mattrax/enterprise-domain/client";
import { optimisticallyUpdateCollection, optimisticUpdate } from "~/lib/optimistic";
import { useCan } from "~/lib/permissions";
import { arrayBufferToBase64, selectFile } from "~/lib/upload-file";
import { cn } from "~/lib/utils";
import Chip from "~/components/settings/status-chip";
import { downloadBlob } from "~/lib/download";
import { apnsIdentityPresentation } from "~/lib/apns-identity-presentation";
import {
  ApplePushDeliveryPanel,
  WindowsDeliveryPanel,
} from "~/components/settings/delivery-panels";

const textareaClass =
  "min-h-28 w-full rounded-lg border border-input bg-surface p-3 font-mono text-base text-foreground outline-none sm:text-xs transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50";

export type ManagementSection = "apple" | "windows" | "android";

export default function ManagementSettingsPage(props: { section: ManagementSection }) {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("management.write");

  /** Keep each platform page from mounting every other platform's queries. */
  const sectionQuery = <T extends { readonly enabled?: unknown }>(
    query: T,
    section: ManagementSection,
  ): T => ({ ...query, enabled: query.enabled === false ? false : props.section === section }) as T;

  const apns = useQuery(() => sectionQuery(enterpriseQueries.apns(params.tenantId), "apple"));

  const apnsIdentity = useQuery(() =>
    sectionQuery(enterpriseQueries.apnsIdentity(params.tenantId), "apple"),
  );

  const identityNotice = () => {
    const identity = apnsIdentity.data;

    return identity?.available && identity.state !== "approved" ? identity : undefined;
  };

  const android = useQuery(() =>
    sectionQuery(enterpriseQueries.android(params.tenantId), "android"),
  );

  const abm = useQuery(() => sectionQuery(enterpriseQueries.abm(params.tenantId), "apple"));

  const asm = useQuery(() => sectionQuery(enterpriseQueries.asm(params.tenantId), "apple"));

  const asmDevices = useQuery(() =>
    sectionQuery(enterpriseQueries.asmDevices(params.tenantId), "apple"),
  );

  const vpp = useQuery(() => sectionQuery(enterpriseQueries.vpp(params.tenantId), "apple"));
  const vppAssets = useQuery(() =>
    sectionQuery(enterpriseQueries.vppAssets(params.tenantId), "apple"),
  );

  const autopilot = useQuery(() =>
    sectionQuery(enterpriseQueries.autopilot(params.tenantId), "windows"),
  );

  const autopilotDevices = useQuery(() =>
    sectionQuery(enterpriseQueries.autopilotDevices(params.tenantId), "windows"),
  );

  const autopilotProfiles = useQuery(() =>
    sectionQuery(enterpriseQueries.autopilotProfiles(params.tenantId), "windows"),
  );

  const connectAndroid = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.createAndroidSignup(params.tenantId),
    onSuccess: (result) => {
      window.location.href = result.url;
    },
  }));

  /** Result of the last manual reconcile, shown inline under the panel. */
  const [androidSyncMessage, setAndroidSyncMessage] = createSignal<string | null>(null);

  const syncAndroid = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncTenantAndroid(params.tenantId),
    onSuccess: async (result) => {
      // A reconcile also retires devices Google no longer lists and resolves
      // command results a dropped notification would have hidden, so the
      // summary reports more than just policy delivery.
      const details = [
        `${result.reconciled} reconciled from Google`,
        result.removed > 0 ? `${result.removed} retired` : null,
        result.commands > 0
          ? `${result.commands} command result${result.commands === 1 ? "" : "s"}`
          : null,
        result.policiesPruned > 0 ? `${result.policiesPruned} old policies deleted` : null,
      ].filter((value): value is string => value !== null);

      setAndroidSyncMessage(
        `Policies: ${result.updated} updated, ${result.skipped} unchanged, ${result.failed} failed. ${details.join(" · ")}.`,
      );
      await qc.invalidateQueries({ queryKey: enterpriseKeys.android(params.tenantId) });
    },
    onError: () => setAndroidSyncMessage(null),
  }));

  const [confirmAndroidDisconnect, setConfirmAndroidDisconnect] = createSignal(false);

  const disconnectAndroid = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.disconnectTenantAndroid(params.tenantId),
    onSuccess: async () => {
      setConfirmAndroidDisconnect(false);
      setAndroidSyncMessage(null);
      await qc.invalidateQueries({ queryKey: enterpriseKeys.android(params.tenantId) });
      await qc.invalidateQueries({ queryKey: enterpriseKeys.list(params.tenantId, "device") });
    },
  }));

  const setAndroidProvisioning = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (provisioningMode: "work-profile" | "fully-managed" | "dedicated") =>
      enterprise.patchTenantAndroid(params.tenantId, { provisioningMode }),
    onSettled: () =>
      void qc.invalidateQueries({ queryKey: enterpriseKeys.android(params.tenantId) }),
  }));

  const toggleAndroid = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (enabled: boolean) => enterprise.patchTenantAndroid(params.tenantId, { enabled }),
    onMutate: async (enabled) =>
      optimisticUpdate<AndroidEnterpriseInfo>(
        qc,
        enterpriseKeys.android(params.tenantId),
        (current) => ({
          ...current,
          // The API flips the stored status to `active` or `disabled`; the
          // enterprise name and device count are reconciled on settle.
          status: enabled ? "active" : "disabled",
          available: enabled ? current.available : false,
          updatedAt: new Date().toISOString(),
        }),
      ),
    onError: (_error, _enabled, restore) => restore?.(),
    onSettled: () =>
      void qc.invalidateQueries({ queryKey: enterpriseKeys.android(params.tenantId) }),
  }));

  const [email, setEmail] = createSignal("");
  const [cert, setCert] = createSignal("");
  const [fileName, setFileName] = createSignal("");
  const [csrError, setCsrError] = createSignal<string>();
  const [step, setStep] = createSignal(1);

  const [abmContent, setAbmContent] = createSignal("");
  const [abmEncoding, setAbmEncoding] = createSignal<"text" | "base64">("text");
  const [abmFileName, setAbmFileName] = createSignal("");
  const [abmClientId, setAbmClientId] = createSignal("");
  const [abmKeyId, setAbmKeyId] = createSignal("");
  const [abmTeamId, setAbmTeamId] = createSignal("");
  const [asmContent, setAsmContent] = createSignal("");
  const [asmFileName, setAsmFileName] = createSignal("");
  const [asmClientId, setAsmClientId] = createSignal("");
  const [asmKeyId, setAsmKeyId] = createSignal("");
  const [asmTeamId, setAsmTeamId] = createSignal("");
  const [asmRosterContent, setAsmRosterContent] = createSignal("");
  const [asmRosterFileName, setAsmRosterFileName] = createSignal("");
  const [asmRosterClientId, setAsmRosterClientId] = createSignal("");
  const [asmRosterClientSecret, setAsmRosterClientSecret] = createSignal("");
  const [asmRosterRefreshToken, setAsmRosterRefreshToken] = createSignal("");
  const [asmEducationEnabled, setAsmEducationEnabled] = createSignal(false);
  const [asmMaximumUsers, setAsmMaximumUsers] = createSignal("");
  const [asmTemporaryOnly, setAsmTemporaryOnly] = createSignal(false);
  const [asmSessionTimeout, setAsmSessionTimeout] = createSignal("");
  const [asmGuestAllowed, setAsmGuestAllowed] = createSignal(true);
  const [vppContent, setVppContent] = createSignal("");
  const [vppEncoding, setVppEncoding] = createSignal<"text" | "base64">("text");
  const [vppFileName, setVppFileName] = createSignal("");

  const chooseAbmFile = async () => {
    try {
      const file = await selectFile(".pem,.p7m,.json,.txt");
      setAbmFileName(file.name);

      if (file.name.toLowerCase().endsWith(".p7m")) {
        setAbmContent(arrayBufferToBase64(await file.arrayBuffer()));
        setAbmEncoding("base64");
      } else {
        setAbmContent(await file.text());
        setAbmEncoding("text");
      }
    } catch {
      // User cancelled.
    }
  };

  const chooseAsmFile = async () => {
    try {
      const file = await selectFile(".pem,.json,.txt");
      setAsmFileName(file.name);
      setAsmContent(await file.text());
    } catch {
      // User cancelled.
    }
  };

  const chooseAsmRosterFile = async () => {
    try {
      const file = await selectFile(".json,.txt");
      setAsmRosterFileName(file.name);
      setAsmRosterContent(await file.text());
    } catch {
      // User cancelled.
    }
  };

  const chooseVppFile = async () => {
    try {
      const file = await selectFile(".vpptoken,.txt,.json");
      setVppFileName(file.name);
      setVppContent(await file.text());
      setVppEncoding("text");
    } catch {
      // User cancelled.
    }
  };

  const uploadAbm = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.uploadAppleBusinessManagerToken(params.tenantId, {
        content: abmContent(),
        encoding: abmEncoding(),
        fileName: abmFileName() || undefined,
        clientId: abmClientId() || undefined,
        keyId: abmKeyId() || undefined,
        teamId: abmTeamId() || undefined,
      }),
    onSuccess: async () => {
      setAbmContent("");
      setAbmFileName("");
      await qc.invalidateQueries({ queryKey: enterpriseKeys.abm(params.tenantId) });
    },
  }));

  const syncAbm = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncAppleBusinessManager(params.tenantId),
    onSuccess: () => qc.invalidateQueries({ queryKey: enterpriseKeys.abm(params.tenantId) }),
  }));

  const deleteAbm = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteAppleBusinessManagerToken(params.tenantId),
    onMutate: async () =>
      optimisticUpdate<AppleBusinessManagerInfo>(
        qc,
        enterpriseKeys.abm(params.tenantId),
        (current) => ({
          ...current,
          configured: false,
          status: "unconfigured",
          credentialType: null,
          appleOrgId: null,
          appleOrgName: null,
          tokenExpiresAt: null,
          mdmServerId: null,
          lastError: null,
          assignedCount: 0,
        }),
      ),
    onError: (_error, _variables, restore) => restore?.(),
    onSettled: () => void qc.invalidateQueries({ queryKey: enterpriseKeys.abm(params.tenantId) }),
  }));

  const uploadAsmApi = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.uploadAsmApiCredential(params.tenantId, {
        content: asmContent(),
        fileName: asmFileName() || undefined,
        clientId: asmClientId() || undefined,
        keyId: asmKeyId() || undefined,
        teamId: asmTeamId() || undefined,
      }),
    onSuccess: async () => {
      setAsmContent("");
      setAsmFileName("");
      await qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) });
    },
  }));

  const deleteAsmApi = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteAsmApiCredential(params.tenantId),
    onMutate: async () =>
      optimisticUpdate<AppleSchoolManagerInfo>(
        qc,
        enterpriseKeys.asm(params.tenantId),
        (current) => ({
          ...current,
          apiConfigured: false,
          status: "unconfigured",
          appleOrgId: null,
          appleOrgName: null,
          mdmServerId: null,
          lastError: null,
          deviceCount: 0,
          assignedCount: 0,
        }),
      ),
    onError: (_error, _variables, restore) => restore?.(),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) });
      void qc.invalidateQueries({ queryKey: enterpriseKeys.asmDevices(params.tenantId) });
    },
  }));

  const syncAsmDeviceList = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncAsmDevices(params.tenantId),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) });
      void qc.invalidateQueries({ queryKey: enterpriseKeys.asmDevices(params.tenantId) });
    },
  }));

  const uploadAsmRoster = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.uploadAsmRosterCredential(params.tenantId, {
        content: asmRosterContent(),
        fileName: asmRosterFileName() || undefined,
        clientId: asmRosterClientId() || undefined,
        clientSecret: asmRosterClientSecret() || undefined,
        refreshToken: asmRosterRefreshToken() || undefined,
      }),
    onSuccess: async () => {
      setAsmRosterContent("");
      setAsmRosterFileName("");
      await qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) });
    },
  }));

  const deleteAsmRoster = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteAsmRosterCredential(params.tenantId),
    onSettled: () => void qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) }),
  }));

  const syncAsmRosterNow = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncAsmRoster(params.tenantId),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) });
      void qc.invalidateQueries({ queryKey: ["enterprise", "users"] });
      void qc.invalidateQueries({ queryKey: ["enterprise", "groups"] });
    },
  }));

  const saveAsmEducation = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.updateAsmEducationSettings(params.tenantId, {
        enabled: asmEducationEnabled(),
        sharedIpad: {
          maximumUsers: asmMaximumUsers().trim() ? Number(asmMaximumUsers()) : null,
          temporarySessionOnly: asmTemporaryOnly(),
          temporarySessionTimeoutSeconds: asmSessionTimeout().trim()
            ? Number(asmSessionTimeout())
            : null,
          guestSessionAllowed: asmGuestAllowed(),
        },
      }),
    onSettled: () => void qc.invalidateQueries({ queryKey: enterpriseKeys.asm(params.tenantId) }),
  }));

  createEffect(
    () => asm.data,
    (data) => {
      if (!data) return;

      setAsmEducationEnabled(data.educationEnabled);
      setAsmMaximumUsers(data.sharedIpadSettings?.maximumUsers?.toString() ?? "");
      setAsmTemporaryOnly(data.sharedIpadSettings?.temporarySessionOnly ?? false);
      setAsmSessionTimeout(data.sharedIpadSettings?.temporarySessionTimeoutSeconds?.toString() ?? "");
      setAsmGuestAllowed(data.sharedIpadSettings?.guestSessionAllowed ?? true);
    },
  );

  const uploadVpp = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.uploadVppToken(params.tenantId, {
        content: vppContent(),
        encoding: vppEncoding(),
        fileName: vppFileName() || undefined,
      }),
    onSuccess: async () => {
      setVppContent("");
      setVppFileName("");
      await qc.invalidateQueries({ queryKey: enterpriseKeys.vpp(params.tenantId) });
    },
  }));

  const syncVpp = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncVpp(params.tenantId),
    onSuccess: () => qc.invalidateQueries({ queryKey: enterpriseKeys.vpp(params.tenantId) }),
  }));

  const deleteVpp = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.deleteVppToken(params.tenantId),
    onMutate: async () =>
      optimisticUpdate<VppInfo>(qc, enterpriseKeys.vpp(params.tenantId), (current) => ({
        ...current,
        configured: false,
        status: "unconfigured",
        appleOrgId: null,
        tokenExpiresAt: null,
        lastError: null,
        assets: 0,
        totalLicenses: 0,
        availableLicenses: 0,
        assignedLicenses: 0,
      })),
    onError: (_error, _variables, restore) => restore?.(),
    onSettled: () => void qc.invalidateQueries({ queryKey: enterpriseKeys.vpp(params.tenantId) }),
  }));

  const [autopilotContent, setAutopilotContent] = createSignal("");
  const [autopilotFileName, setAutopilotFileName] = createSignal("");
  const [profileName, setProfileName] = createSignal("");
  const [profileDescription, setProfileDescription] = createSignal("");

  const [profileMode, setProfileMode] = createSignal<
    "userDriven" | "selfDeploying" | "preProvisioned"
  >("userDriven");

  const [profileJoinType, setProfileJoinType] = createSignal<
    "azureADJoin" | "azureADJoinUsingDeviceAuth" | "hybridAzureADJoin"
  >("azureADJoin");

  const [profileNameTemplate, setProfileNameTemplate] = createSignal("");
  const [profileLocale, setProfileLocale] = createSignal("");
  const [profileTimezone, setProfileTimezone] = createSignal("");
  const [profileDevicePreparation, setProfileDevicePreparation] = createSignal(false);
  const [profileGroupId, setProfileGroupId] = createSignal("");
  const [editingProfileId, setEditingProfileId] = createSignal<string | null>(null);

  const resetProfileForm = () => {
    setEditingProfileId(null);
    setProfileName("");
    setProfileDescription("");
    setProfileMode("userDriven");
    setProfileJoinType("azureADJoin");
    setProfileNameTemplate("");
    setProfileLocale("");
    setProfileTimezone("");
    setProfileDevicePreparation(false);
    setProfileGroupId("");
  };

  const invalidateAutopilot = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: enterpriseKeys.autopilot(params.tenantId) }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.autopilotDevices(params.tenantId) }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.autopilotProfiles(params.tenantId) }),
    ]);
  };

  const chooseAutopilotFile = async () => {
    try {
      const file = await selectFile(".csv,.txt");
      setAutopilotFileName(file.name);
      setAutopilotContent(await file.text());
    } catch {
      // User cancelled.
    }
  };

  const importAutopilot = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.importAutopilotDevices(params.tenantId, {
        content: autopilotContent(),
        format: autopilotFileName().toLowerCase().endsWith(".csv") ? "csv" : "text",
      }),
    onSuccess: async (result) => {
      if (result.imported > 0) {
        setAutopilotContent("");
        setAutopilotFileName("");
      }

      await invalidateAutopilot();
    },
  }));

  const syncAutopilot = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncAutopilotDevices(params.tenantId),
    onSuccess: invalidateAutopilot,
  }));

  const deleteAutopilotDevice = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (serial: string) => enterprise.deleteAutopilotDevice(params.tenantId, serial),
    onMutate: async (serial) =>
      optimisticallyUpdateCollection(
        qc,
        enterpriseKeys.autopilotDevices(params.tenantId),
        "devices",
        (devices: AutopilotDeviceInfo[]) => devices.filter((device) => device.serial !== serial),
      ),
    onError: (_error, _serial, restore) => restore?.(),
    onSettled: () => void invalidateAutopilot(),
  }));

  const saveAutopilotProfile = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => {
      const payload = {
        name: profileName(),
        description: profileDescription() || null,
        deploymentMode: profileMode(),
        joinType: profileJoinType(),
        deviceNameTemplate: profileNameTemplate() || null,
        locale: profileLocale() || null,
        timezone: profileTimezone() || null,
        enableDevicePreparation: profileDevicePreparation(),
        assignedGroupId: profileGroupId() || null,
      };

      const editing = editingProfileId();

      return editing
        ? enterprise.updateAutopilotProfile(params.tenantId, editing, payload)
        : enterprise.createAutopilotProfile(params.tenantId, payload);
    },
    onMutate: async () => {
      const editing = editingProfileId();

      // Creates are server-numbered; only an edit can be shown ahead of the
      // response.
      if (!editing) return;

      return optimisticallyUpdateCollection(
        qc,
        enterpriseKeys.autopilotProfiles(params.tenantId),
        "profiles",
        (profiles: AutopilotProfileInfo[]) =>
          profiles.map((profile): AutopilotProfileInfo =>
            profile.id === editing
              ? {
                  ...profile,
                  name: profileName(),
                  description: profileDescription() || null,
                  deploymentMode: profileMode(),
                  joinType: profileJoinType(),
                  deviceNameTemplate: profileNameTemplate() || null,
                  locale: profileLocale() || null,
                  timezone: profileTimezone() || null,
                  enableDevicePreparation: profileDevicePreparation(),
                  assignedGroupId: profileGroupId() || null,
                }
              : profile,
          ),
      );
    },
    onSuccess: () => {
      resetProfileForm();
      void invalidateAutopilot();
    },
    onError: (_error, _variables, restore) => restore?.(),
  }));

  const assignAutopilotProfile = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: (input: { profileId: string; groupId: string }) =>
      enterprise.assignAutopilotProfile(params.tenantId, input.profileId, input.groupId),
    onMutate: async (input) =>
      optimisticallyUpdateCollection(
        qc,
        enterpriseKeys.autopilotProfiles(params.tenantId),
        "profiles",
        (profiles: AutopilotProfileInfo[]) =>
          profiles.map((profile): AutopilotProfileInfo =>
            profile.id === input.profileId
              ? { ...profile, assignedGroupId: input.groupId }
              : profile,
          ),
      ),
    onError: (_error, _variables, restore) => restore?.(),
    onSettled: () => void invalidateAutopilot(),
  }));

  const downloadCsr = async () => {
    setCsrError(undefined);

    try {
      const data = await enterprise.getApnsCsr(params.tenantId);
      const bytes = Uint8Array.from(atob(data.plist), (char) => char.charCodeAt(0));
      downloadBlob(new Blob([bytes], { type: "application/x-plist" }), "mattrax-push-csr.plist");
      setStep(2);
      void qc.invalidateQueries({ queryKey: enterpriseKeys.apnsIdentity(params.tenantId) });
    } catch (error) {
      setCsrError(errorMessage(raisedFailure(error), "Could not download the CSR"));
    }
  };

  const chooseCert = async () => {
    try {
      const file = await selectFile(".pem,.cer,.crt");
      setFileName(file.name);
      setCert(await file.text());
    } catch {
      // User cancelled.
    }
  };

  const upload = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.uploadApns(params.tenantId, { email: email(), cert: cert() }),
    onSuccess: async () => {
      setCert("");
      setFileName("");
      setStep(1);
      await qc.invalidateQueries({ queryKey: enterpriseKeys.apns(params.tenantId) });
    },
  }));

  return (
    <div class="grid gap-5 xl:grid-cols-2">
      <QueryError
        class="xl:col-span-2"
        error={
          props.section === "android"
            ? android.error
            : props.section === "apple"
              ? (apns.error ?? apnsIdentity.error)
              : undefined
        }
        onRetry={() => {
          void apns.refetch();
          void apnsIdentity.refetch();
          void android.refetch();
        }}
      />

      <Show when={props.section === "apple"}>
        <Panel
          class="xl:col-span-2"
          title="Apple push notifications"
          description="APNs wakes enrolled Apple devices so policy and app changes apply immediately instead of waiting for the next poll."
        >
          <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
            <Show when={apns.data}>
              {(data) => (
                <Show when={data().configured}>
                  <span class="inline-flex items-center gap-1.5 text-xs font-medium text-foreground">
                    <span class="size-1.5 rounded-full bg-success" />
                    Configured
                  </span>
                </Show>
              )}
            </Show>
            <Show when={apns.data?.topic}>
              <span class="break-all font-mono text-xs text-muted-foreground">
                {apns.data.topic}
              </span>
            </Show>
            <Show when={apns.data?.email}>
              <span class="text-xs text-muted-foreground">· {apns.data.email}</span>
            </Show>
            <Show when={apns.data?.expiresAt}>
              <span class="text-xs text-muted-foreground">
                · expires{" "}
                <TimeHoverCard
                  label="APNs certificate expires"
                  value={apns.data.expiresAt}
                  display="local"
                  class="inline w-auto"
                />
              </span>
            </Show>
          </div>

          <Show when={identityNotice()}>
            {(identity) => {
              const presentation = () => apnsIdentityPresentation(identity().state);

              return (
                <div class="mt-4 flex items-start gap-3 rounded-lg border border-border bg-muted/40 p-4 text-xs">
                  <Chip capitalize tone={presentation().tone}>
                    {presentation().label}
                  </Chip>
                  <div class="min-w-0 flex-1">
                    <p class="leading-relaxed text-muted-foreground">
                      {identity().message || presentation().description}
                    </p>
                    <p class="mt-1 text-muted-foreground">
                      Download CSR still generates the manual CSR you can sign at Apple yourself.
                    </p>
                  </div>
                </div>
              );
            }}
          </Show>

          <Show
            when={apns.data && !apns.data.configured}
            fallback={
              <Show when={apns.data}>
                <div class="mt-4 flex items-start gap-3 rounded-lg border border-success/25 bg-success/[0.06] p-4 text-xs">
                  <span class="mt-0.5 inline-flex shrink-0 text-success">
                    <CheckCircle2 class="size-4" />
                  </span>
                  <div>
                    <p class="font-medium text-foreground">
                      Apple devices can receive push notifications
                    </p>
                    <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                      Renew the certificate before it expires to keep devices checking in promptly.
                    </p>
                  </div>
                </div>
              </Show>
            }
          >
            <SetupNotice
              class="mt-4"
              title="APNs setup required"
              description="Without APNs, enrolled Apple devices only apply changes when they next poll."
            />
          </Show>

          <ol class="mt-5 grid gap-3 md:grid-cols-3">
            <Step
              index={1}
              active={step() >= 1}
              title="Download a CSR"
              body="Mattrax generates a private key and certificate signing request."
            />
            <Step
              index={2}
              active={step() >= 2}
              title="Upload to Apple"
              body="Sign in to identity.apple.com/pushcert and upload the CSR."
            />
            <Step
              index={3}
              active={step() >= 3}
              title="Upload the certificate"
              body="Paste the signed .pem certificate below to finish setup."
            />
          </ol>

          <Show
            when={writable()}
            fallback={
              <p class="mt-4 text-xs text-muted-foreground">
                Your role cannot manage push certificates. Ask an administrator to download the CSR
                and upload the signed certificate.
              </p>
            }
          >
            <div class="mt-4 flex flex-wrap gap-2">
              <Button variant="outline" onClick={downloadCsr}>
                <Download class="size-4" />
                Download CSR
              </Button>
              <Button variant="outline" onClick={() => setStep(3)}>
                I already have a certificate
              </Button>
            </div>
          </Show>
          <Show when={csrError()}>
            <p class="mt-3 text-xs text-destructive">{csrError()}</p>
          </Show>
          <Show when={apnsIdentity.data?.available && apnsIdentity.data.state === "approved"}>
            <p class="mt-3 text-xs text-muted-foreground">
              Vendor signing approved. The CSR is signed by Mattrax; the Apple account and push
              certificate stay yours.
            </p>
          </Show>

          <Show when={step() >= 3 || apns.data?.configured}>
            <form
              class="mt-5 space-y-4 border-t border-border pt-5"
              onSubmit={(event) => {
                event.preventDefault();
                upload.mutate();
              }}
            >
              <Field label="Apple ID used for the certificate">
                <Input
                  type="email"
                  required
                  placeholder="you@example.com"
                  value={email()}
                  onInput={(event) => setEmail(event.currentTarget.value)}
                />
              </Field>
              <Field label="Push certificate (.pem)">
                <div class="flex flex-wrap items-center gap-2">
                  <Button type="button" variant="outline" onClick={chooseCert}>
                    Choose file
                  </Button>
                  <Show when={fileName()}>
                    <span class="min-w-0 break-all text-xs text-muted-foreground">
                      {fileName()}
                    </span>
                  </Show>
                </div>
              </Field>
              <Show when={cert()}>
                <pre class="max-h-32 overflow-auto rounded-lg border border-border bg-muted p-3 font-mono text-xs text-muted-foreground">
                  {cert().slice(0, 600)}
                  {cert().length > 600 ? "\n…" : ""}
                </pre>
              </Show>
              <ErrorText error={upload.error} />
              <Button type="submit" disabled={!writable() || upload.isPending || !cert()}>
                {upload.isPending ? "Uploading…" : "Save certificate"}
              </Button>
            </form>
          </Show>
        </Panel>
      </Show>

      <Show when={props.section === "windows"}>
        <Panel title="Windows">
          <div class="flex items-start gap-3 text-xs">
            <span class="flex size-8 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
              <MonitorSmartphone class="size-4" />
            </span>
            <div class="min-w-0">
              <p class="font-medium text-foreground">Windows MDM enrollment</p>
              <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                Discovery, WSTEP enrollment and certificate issuance are implemented. Policy
                management is next.
              </p>
              <Chip capitalize tone="success" class="mt-3">
                Enrollment available
              </Chip>
            </div>
          </div>
        </Panel>
      </Show>

      <Show when={props.section === "android"}>
        <Panel title="Android">
          <div class="flex items-start gap-3 text-xs">
            <span class="flex size-8 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
              <Smartphone class="size-4" />
            </span>
            <div class="min-w-0 flex-1 space-y-3">
              <div class="flex flex-wrap items-center gap-2">
                <p class="font-medium text-foreground">Android Enterprise</p>
                <Show when={android.data}>
                  {(data) => (
                    <Chip
                      capitalize
                      tone={
                        data().status === "active"
                          ? "success"
                          : data().configured
                            ? "warning"
                            : "neutral"
                      }
                    >
                      {!data().configured ? "Not configured" : data().status}
                    </Chip>
                  )}
                </Show>
              </div>
              <Show
                when={android.data}
                fallback={
                  <Show when={!android.error}>
                    <LoadingState label="Loading Android Enterprise…" size={16} />
                  </Show>
                }
              >
                {(data) => (
                  <>
                    <Show when={!data().configured}>
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        Android Enterprise is not available on this deployment yet. Your Mattrax
                        operator needs to connect a Google Cloud project before you can link it here
                        and enroll Android devices.
                      </p>
                    </Show>
                    <Show when={data().configured && !data().enterpriseName}>
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        Connect a Google Cloud project so Mattrax can create an Android enterprise,
                        push policies and receive enrollment notifications. Google hosts the signup
                        flow; you return here automatically.
                      </p>
                      <Button
                        onClick={() => connectAndroid.mutate()}
                        disabled={!writable() || connectAndroid.isPending}
                      >
                        {connectAndroid.isPending
                          ? "Opening Google…"
                          : "Connect Android Enterprise"}
                      </Button>
                    </Show>
                    <Show when={data().configured && data().enterpriseName}>
                      <div class="space-y-1 text-xs leading-relaxed text-muted-foreground">
                        <p class="break-all font-mono text-xs text-foreground">
                          {data().enterpriseName}
                        </p>
                        <label class="flex flex-wrap items-center gap-2">
                          <span class="font-medium text-foreground">New devices enroll as</span>
                          <NativeSelect
                            class="w-auto"
                            aria-label="Android provisioning mode"
                            value={data().provisioningMode}
                            disabled={!writable() || setAndroidProvisioning.isPending}
                            onChange={(event) => {
                              const mode = event.currentTarget.value;

                              if (
                                mode === "work-profile" ||
                                mode === "fully-managed" ||
                                mode === "dedicated"
                              )
                                setAndroidProvisioning.mutate(mode);
                            }}
                          >
                            <option value="work-profile">
                              Work profile (personal devices allowed)
                            </option>
                            <option value="fully-managed">Fully managed (company owned)</option>
                            <option value="dedicated">Dedicated device (no user)</option>
                          </NativeSelect>
                        </label>
                        <p class="text-xs leading-relaxed text-subtle-foreground">
                          Applies to enrollment tokens issued from now on. Each device page shows
                          the mode Google actually provisioned.
                        </p>
                        <Show when={data().pubsubTopic}>
                          <p class="break-all">Topic: {data().pubsubTopic}</p>
                        </Show>
                        <Show when={data().pubsubSubscription}>
                          <p class="break-all">Subscription: {data().pubsubSubscription}</p>
                        </Show>
                        <p>
                          {data().deviceCount} Android device
                          {data().deviceCount === 1 ? "" : "s"} linked
                          <Show when={data().lastSyncedAt} fallback={" · not synced yet"}>
                            {" · last sync "}
                            <TimeHoverCard
                              label="Last sync"
                              value={data().lastSyncedAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </Show>
                        </p>
                      </div>
                      <div class="flex flex-wrap gap-2">
                        <Show when={data().status !== "active"}>
                          <Button
                            variant="outline"
                            onClick={() => toggleAndroid.mutate(true)}
                            disabled={!writable() || toggleAndroid.isPending}
                          >
                            Enable Android delivery
                          </Button>
                        </Show>
                        <Show when={data().status === "active"}>
                          <Button
                            variant="outline"
                            onClick={() => syncAndroid.mutate()}
                            disabled={!writable() || syncAndroid.isPending}
                          >
                            <RotateCcw class="size-4" />
                            {syncAndroid.isPending ? "Syncing…" : "Sync devices & policies"}
                          </Button>
                          <Button
                            variant="outline"
                            onClick={() => toggleAndroid.mutate(false)}
                            disabled={!writable() || toggleAndroid.isPending}
                          >
                            Disable
                          </Button>
                          <Button
                            variant="ghost"
                            onClick={() => setConfirmAndroidDisconnect(true)}
                            disabled={!writable() || disconnectAndroid.isPending}
                          >
                            <span class="text-destructive">Disconnect</span>
                          </Button>
                        </Show>
                      </div>
                    </Show>
                    <Show when={androidSyncMessage()}>
                      <p class="rounded-lg border border-success/25 bg-success/[0.06] p-3 text-xs leading-relaxed text-success">
                        {androidSyncMessage()}
                      </p>
                    </Show>
                    <Show when={data().lastError}>
                      <p class="rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                        {data().lastError}
                      </p>
                    </Show>
                    <ConfirmDialog
                      open={confirmAndroidDisconnect()}
                      onOpenChange={setConfirmAndroidDisconnect}
                      title="Disconnect Android Enterprise?"
                      description="This deletes the Google enterprise, including its policies and every device record in Google. Android Device Policy is removed from managed devices and they stop being managed. Device rows in Mattrax stay, marked unenrolled."
                      confirmLabel="Disconnect"
                      destructive
                      pending={disconnectAndroid.isPending}
                      onConfirm={() => disconnectAndroid.mutate()}
                    />
                  </>
                )}
              </Show>
              <ErrorText
                error={
                  connectAndroid.error ??
                  syncAndroid.error ??
                  toggleAndroid.error ??
                  setAndroidProvisioning.error ??
                  disconnectAndroid.error
                }
              />
            </div>
          </div>
        </Panel>
      </Show>

      <Show when={props.section === "apple"}>
        <Panel title="Apple Business Manager">
          <div class="flex items-start gap-3 text-xs">
            <span class="flex size-8 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
              <ShieldCheck class="size-4" />
            </span>
            <div class="min-w-0 flex-1 space-y-3">
              <QueryError error={abm.error} onRetry={() => void abm.refetch()} />
              <div class="flex flex-wrap items-center gap-2">
                <p class="font-medium text-foreground">Automated Device Enrollment</p>
                <Show when={abm.data}>
                  {(data) => (
                    <Chip
                      capitalize
                      tone={
                        data().status === "active"
                          ? "success"
                          : data().configured
                            ? "warning"
                            : "neutral"
                      }
                    >
                      {!data().configured ? "Not configured" : data().status}
                    </Chip>
                  )}
                </Show>
              </div>
              <Show
                when={abm.data}
                fallback={
                  <Show when={!abm.error}>
                    <LoadingState label="Loading Apple Business Manager…" size={16} />
                  </Show>
                }
              >
                {(data) => (
                  <>
                    <Show when={!data().configured}>
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        Connect Apple Business Manager to see pre-enrollment devices and assign them
                        to Mattrax. Create an API account in Apple Business Manager → Settings →
                        API, download its private key, then upload it here with the Client ID and
                        Key ID.
                      </p>
                    </Show>
                    <Show when={data().configured}>
                      <div class="space-y-1 text-xs leading-relaxed text-muted-foreground">
                        <Show when={data().appleOrgName}>
                          <p>{data().appleOrgName}</p>
                        </Show>
                        <Show when={data().appleOrgId}>
                          <p class="break-all font-mono text-xs text-foreground">
                            {data().appleOrgId}
                          </p>
                        </Show>
                        <Show when={data().credentialType === "legacy_dep"}>
                          <p class="rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-warning-foreground">
                            This tenant has a legacy DEP .p7m server token. Mattrax syncs through
                            the Apple Business API; create an API account and upload its .pem key
                            with the Client ID and Key ID to enable device sync and assignment.
                          </p>
                        </Show>
                        <p>
                          {data().deviceCount} ABM device{data().deviceCount === 1 ? "" : "s"} ·{" "}
                          {data().assignedCount} assigned
                          <Show when={data().lastSyncedAt} fallback={" · not synced yet"}>
                            {" · last sync "}
                            <TimeHoverCard
                              label="Last sync"
                              value={data().lastSyncedAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </Show>
                        </p>
                        <Show when={data().tokenExpiresAt}>
                          <p>
                            Credential expires{" "}
                            <TimeHoverCard
                              label="Credential expires"
                              value={data().tokenExpiresAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </p>
                        </Show>
                      </div>
                      <div class="flex flex-wrap gap-2">
                        <Button
                          variant="outline"
                          onClick={() => syncAbm.mutate()}
                          disabled={
                            !writable() ||
                            syncAbm.isPending ||
                            data().credentialType === "legacy_dep"
                          }
                        >
                          <RotateCcw class="size-4" />
                          {syncAbm.isPending ? "Syncing…" : "Sync devices"}
                        </Button>
                        <Button
                          variant="outline"
                          onClick={() => deleteAbm.mutate()}
                          disabled={!writable() || deleteAbm.isPending}
                        >
                          Remove token
                        </Button>
                      </div>
                      <Show when={data().lastError}>
                        <p class="rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                          {data().lastError}
                        </p>
                      </Show>
                    </Show>
                    <form
                      class="space-y-3 border-t border-border pt-4"
                      onSubmit={(event) => {
                        event.preventDefault();
                        uploadAbm.mutate();
                      }}
                    >
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        Upload the Apple Business Manager API private key (.pem) with its Client ID
                        and Key ID, or a legacy .p7m server token. Credentials are stored encrypted
                        and never shown again.
                      </p>
                      <div class="grid gap-3 md:grid-cols-3">
                        <Field label="Client ID">
                          <Input
                            placeholder="BUSINESSAPI.…"
                            value={abmClientId()}
                            onInput={(event) => setAbmClientId(event.currentTarget.value)}
                          />
                        </Field>
                        <Field label="Key ID">
                          <Input
                            value={abmKeyId()}
                            onInput={(event) => setAbmKeyId(event.currentTarget.value)}
                          />
                        </Field>
                        <Field label="Team ID (optional)">
                          <Input
                            value={abmTeamId()}
                            onInput={(event) => setAbmTeamId(event.currentTarget.value)}
                          />
                        </Field>
                      </div>
                      <div class="flex flex-wrap items-center gap-2">
                        <Button
                          type="button"
                          variant="outline"
                          data-testid="abm-token-file"
                          disabled={!writable()}
                          onClick={chooseAbmFile}
                        >
                          Choose file
                        </Button>
                        <Show when={abmFileName()}>
                          <span class="min-w-0 break-all text-xs text-muted-foreground">
                            {abmFileName()}
                          </span>
                        </Show>
                      </div>
                      <ErrorText error={uploadAbm.error ?? syncAbm.error ?? deleteAbm.error} />
                      <Button
                        type="submit"
                        disabled={!writable() || uploadAbm.isPending || !abmContent()}
                      >
                        {uploadAbm.isPending ? "Validating…" : "Save ABM credential"}
                      </Button>
                    </form>
                  </>
                )}
              </Show>
            </div>
          </div>
        </Panel>
      </Show>

      <Show when={props.section === "apple"}>
        <Panel title="Apple School Manager">
          <div class="flex items-start gap-3 text-xs">
            <span class="flex size-8 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
              <ShieldCheck class="size-4" />
            </span>
            <div class="min-w-0 flex-1 space-y-3">
              <QueryError error={asm.error} onRetry={() => void asm.refetch()} />
              <div class="flex flex-wrap items-center gap-2">
                <p class="font-medium text-foreground">Education devices and rosters</p>
                <Show when={asm.data}>
                  {(data) => (
                    <Chip
                      capitalize
                      tone={
                        data().status === "active"
                          ? "success"
                          : data().apiConfigured
                            ? "warning"
                            : "neutral"
                      }
                    >
                      {!data().apiConfigured ? "No API account" : data().status}
                    </Chip>
                  )}
                </Show>
              </div>
              <Show
                when={asm.data}
                fallback={
                  <Show when={!asm.error}>
                    <LoadingState label="Loading Apple School Manager…" size={16} />
                  </Show>
                }
              >
                {(data) => (
                  <>
                    <p class="text-xs leading-relaxed text-muted-foreground">
                      Connect an Apple School Manager API account for device assignment and ADE, and
                      authorize the Roster API app for users and classes. Apple exposes devices
                      through the school API and rosters through a separate OAuth grant; one can be
                      connected without the other.
                    </p>
                    <div class="space-y-1 text-xs leading-relaxed text-muted-foreground">
                      <Show when={data().appleOrgName}>
                        <p>{data().appleOrgName}</p>
                      </Show>
                      <Show when={data().appleOrgId}>
                        <p class="break-all font-mono text-xs text-foreground">
                          {data().appleOrgId}
                        </p>
                      </Show>
                      <p>
                        {data().deviceCount} ASM device{data().deviceCount === 1 ? "" : "s"} ·{" "}
                        {data().assignedCount} assigned
                        <Show when={data().lastSyncedAt} fallback={" · not synced yet"}>
                          {" · last sync "}
                          <TimeHoverCard
                            label="Last ASM device sync"
                            value={data().lastSyncedAt}
                            display="local"
                            class="inline w-auto"
                          />
                        </Show>
                      </p>
                      <p>
                        Roster API{" "}
                        {data().rosterConfigured
                          ? `connected${data().rosterOrgName ? ` to ${data().rosterOrgName}` : ""}`
                          : "not connected"}
                        <Show when={data().rosterCounts}>
                          {(counts) => (
                            <>
                              {" · "}
                              {counts().users} user{counts().users === 1 ? "" : "s"} ·{" "}
                              {counts().classes} class{counts().classes === 1 ? "" : "es"}
                            </>
                          )}
                        </Show>
                      </p>
                      <Show when={data().rosterLastSyncedAt}>
                        <p>
                          Rosters synced{" "}
                          <TimeHoverCard
                            label="Last roster sync"
                            value={data().rosterLastSyncedAt}
                            display="local"
                            class="inline w-auto"
                          />
                        </p>
                      </Show>
                    </div>
                    <div class="flex flex-wrap gap-2">
                      <Button
                        variant="outline"
                        onClick={() => syncAsmDeviceList.mutate()}
                        disabled={!writable() || !data().apiConfigured || syncAsmDeviceList.isPending}
                      >
                        <RotateCcw class="size-4" />
                        {syncAsmDeviceList.isPending ? "Syncing…" : "Sync devices"}
                      </Button>
                      <Button
                        variant="outline"
                        onClick={() => syncAsmRosterNow.mutate()}
                        disabled={!writable() || !data().rosterConfigured || syncAsmRosterNow.isPending}
                      >
                        <RotateCcw class="size-4" />
                        {syncAsmRosterNow.isPending ? "Syncing…" : "Sync rosters"}
                      </Button>
                      <Show when={data().apiConfigured}>
                        <Button
                          variant="outline"
                          onClick={() => deleteAsmApi.mutate()}
                          disabled={!writable() || deleteAsmApi.isPending}
                        >
                          Remove API account
                        </Button>
                      </Show>
                      <Show when={data().rosterConfigured}>
                        <Button
                          variant="outline"
                          onClick={() => deleteAsmRoster.mutate()}
                          disabled={!writable() || deleteAsmRoster.isPending}
                        >
                          Disconnect rosters
                        </Button>
                      </Show>
                    </div>
                    <Show when={data().lastError}>
                      <p class="rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                        {data().lastError}
                      </p>
                    </Show>
                    <Show when={data().rosterLastError}>
                      <p class="rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                        {data().rosterLastError}
                      </p>
                    </Show>
                    <Show when={!data().apiConfigured}>
                      <form
                        class="space-y-3 border-t border-border pt-4"
                        onSubmit={(event) => {
                          event.preventDefault();
                          uploadAsmApi.mutate();
                        }}
                      >
                        <p class="text-xs leading-relaxed text-muted-foreground">
                          Create an API account in Apple School Manager → Settings → API keys. The
                          credential must have the school API scope; Mattrax validates it before
                          storing it encrypted.
                        </p>
                        <div class="grid gap-3 md:grid-cols-3">
                          <Field label="Client ID">
                            <Input
                              value={asmClientId()}
                              onInput={(event) => setAsmClientId(event.currentTarget.value)}
                            />
                          </Field>
                          <Field label="Key ID">
                            <Input
                              value={asmKeyId()}
                              onInput={(event) => setAsmKeyId(event.currentTarget.value)}
                            />
                          </Field>
                          <Field label="Team ID (optional)">
                            <Input
                              value={asmTeamId()}
                              onInput={(event) => setAsmTeamId(event.currentTarget.value)}
                            />
                          </Field>
                        </div>
                        <div class="flex flex-wrap items-center gap-2">
                          <Button type="button" variant="outline" onClick={chooseAsmFile}>
                            Choose .pem
                          </Button>
                          <Show when={asmFileName()}>
                            <span class="min-w-0 break-all text-xs text-muted-foreground">
                              {asmFileName()}
                            </span>
                          </Show>
                        </div>
                        <ErrorText error={uploadAsmApi.error} />
                        <Button
                          type="submit"
                          disabled={!writable() || uploadAsmApi.isPending || !asmContent()}
                        >
                          {uploadAsmApi.isPending ? "Validating…" : "Save ASM API credential"}
                        </Button>
                      </form>
                    </Show>
                    <Show when={!data().rosterConfigured}>
                      <form
                        class="space-y-3 border-t border-border pt-4"
                        onSubmit={(event) => {
                          event.preventDefault();
                          uploadAsmRoster.mutate();
                        }}
                      >
                        <p class="text-xs leading-relaxed text-muted-foreground">
                          Authorize the Mattrax app for Roster API user and class access in Apple
                          School Manager, then upload the OAuth JSON bundle containing{" "}
                          <span class="font-mono">clientId</span>,{" "}
                          <span class="font-mono">clientSecret</span> and{" "}
                          <span class="font-mono">refreshToken</span>. Users and classes are
                          imported into the tenant directory; duplicate people owned by another
                          directory source are left alone.
                        </p>
                        <div class="grid gap-3 md:grid-cols-3">
                          <Field label="Client ID">
                            <Input
                              value={asmRosterClientId()}
                              onInput={(event) => setAsmRosterClientId(event.currentTarget.value)}
                            />
                          </Field>
                          <Field label="Client secret">
                            <Input
                              type="password"
                              value={asmRosterClientSecret()}
                              onInput={(event) => setAsmRosterClientSecret(event.currentTarget.value)}
                            />
                          </Field>
                          <Field label="Refresh token">
                            <Input
                              type="password"
                              value={asmRosterRefreshToken()}
                              onInput={(event) => setAsmRosterRefreshToken(event.currentTarget.value)}
                            />
                          </Field>
                        </div>
                        <div class="flex flex-wrap items-center gap-2">
                          <Button type="button" variant="outline" onClick={chooseAsmRosterFile}>
                            Choose JSON
                          </Button>
                          <Show when={asmRosterFileName()}>
                            <span class="min-w-0 break-all text-xs text-muted-foreground">
                              {asmRosterFileName()}
                            </span>
                          </Show>
                        </div>
                        <ErrorText error={uploadAsmRoster.error} />
                        <Button
                          type="submit"
                          disabled={
                            !writable() ||
                            uploadAsmRoster.isPending ||
                            (!asmRosterContent() &&
                              (!asmRosterClientId() ||
                                !asmRosterClientSecret() ||
                                !asmRosterRefreshToken()))
                          }
                        >
                          {uploadAsmRoster.isPending ? "Validating…" : "Save Roster credential"}
                        </Button>
                      </form>
                    </Show>
                    <div class="space-y-3 border-t border-border pt-4">
                      <div class="flex items-center justify-between gap-3">
                        <div>
                          <p class="font-medium text-foreground">Shared iPad settings</p>
                          <p class="text-xs leading-relaxed text-muted-foreground">
                            Delivered to every iPad in a device enrollment for this tenant.
                            Settings take effect only when the device is actually in Shared iPad
                            mode; Apple does not report that mode, so Mattrax cannot detect it.
                            Disabling education removes the guest-session restriction but does not
                            revert temporary-session or resident-user values already sent.
                          </p>
                        </div>
                        <CheckboxField
                          checked={asmEducationEnabled()}
                          onCheckedChange={setAsmEducationEnabled}
                          label="Education features"
                        />
                      </div>
                      <Show when={asmEducationEnabled()}>
                        <div class="grid gap-3 md:grid-cols-2">
                          <Field label="Maximum resident users">
                            <Input
                              type="number"
                              min="1"
                              max="1000"
                              disabled={asmTemporaryOnly()}
                              placeholder={
                                asmTemporaryOnly()
                                  ? "Ignored for temporary sessions only"
                                  : "Apple default (10)"
                              }
                              value={asmTemporaryOnly() ? "" : asmMaximumUsers()}
                              onInput={(event) => setAsmMaximumUsers(event.currentTarget.value)}
                            />
                          </Field>
                          <Field label="Temporary session timeout (seconds)">
                            <Input
                              type="number"
                              min="30"
                              max="129600"
                              placeholder="Apple default"
                              value={asmSessionTimeout()}
                              onInput={(event) => setAsmSessionTimeout(event.currentTarget.value)}
                            />
                          </Field>
                        </div>
                        <div class="flex flex-wrap gap-4">
                          <CheckboxField
                            checked={asmTemporaryOnly()}
                            onCheckedChange={(checked) => {
                              setAsmTemporaryOnly(checked);
                              if (checked) setAsmGuestAllowed(true);
                            }}
                            label="Temporary sessions only"
                          />
                          <CheckboxField
                            checked={asmGuestAllowed()}
                            onCheckedChange={setAsmGuestAllowed}
                            disabled={asmTemporaryOnly()}
                            label="Allow guest sessions"
                            description={
                              asmTemporaryOnly()
                                ? "Required while temporary sessions are the only mode."
                                : undefined
                            }
                          />
                        </div>
                      </Show>
                      <ErrorText error={saveAsmEducation.error} />
                      <Button
                        variant="outline"
                        onClick={() => saveAsmEducation.mutate()}
                        disabled={!writable() || saveAsmEducation.isPending}
                      >
                        {saveAsmEducation.isPending ? "Saving…" : "Save education settings"}
                      </Button>
                    </div>
                    <Show when={asmDevices.data && asmDevices.data.devices.length > 0}>
                      <div class="space-y-1 border-t border-border pt-3 text-xs">
                        <p class="font-medium text-foreground">Devices</p>
                        <For each={asmDevices.data?.devices ?? []}>
                          {(device) => (
                            <p class="flex flex-wrap items-center gap-2 text-muted-foreground">
                              <span class="font-mono text-foreground">{device.serial}</span>
                              <span>{device.model ?? device.deviceFamily ?? "Unknown model"}</span>
                              <span>{device.enrollmentState.toLowerCase()}</span>
                            </p>
                          )}
                        </For>
                      </div>
                    </Show>
                  </>
                )}
              </Show>
            </div>
          </div>
        </Panel>
      </Show>

      <Show when={props.section === "apple"}>
        <Panel title="Apps and Books (VPP)">
          <div class="flex items-start gap-3 text-xs">
            <span class="flex size-8 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
              <Boxes class="size-4" />
            </span>
            <div class="min-w-0 flex-1 space-y-3">
              <QueryError error={vpp.error} onRetry={() => void vpp.refetch()} />
              <div class="flex flex-wrap items-center gap-2">
                <p class="font-medium text-foreground">Volume licences</p>
                <Show when={vpp.data}>
                  {(data) => (
                    <Chip
                      capitalize
                      tone={
                        data().status === "active"
                          ? "success"
                          : data().configured
                            ? "warning"
                            : "neutral"
                      }
                    >
                      {!data().configured ? "Not configured" : data().status}
                    </Chip>
                  )}
                </Show>
              </div>
              <Show
                when={vpp.data}
                fallback={
                  <Show when={!vpp.error}>
                    <LoadingState label="Loading Apps and Books…" size={16} />
                  </Show>
                }
              >
                {(data) => (
                  <>
                    <Show when={!data().configured}>
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        Upload an Apps and Books content token (.vpptoken) to install purchased apps
                        on devices with a consumed licence.
                      </p>
                    </Show>
                    <Show when={data().configured}>
                      <div class="space-y-1 text-xs leading-relaxed text-muted-foreground">
                        <Show when={data().appleOrgId}>
                          <p class="break-all font-mono text-xs text-foreground">
                            {data().appleOrgId}
                          </p>
                        </Show>
                        <p>
                          {data().assets} asset{data().assets === 1 ? "" : "s"} ·{" "}
                          {data().availableLicenses} available · {data().assignedLicenses} assigned
                          <Show when={data().lastSyncedAt} fallback={" · not synced yet"}>
                            {" · last sync "}
                            <TimeHoverCard
                              label="Last sync"
                              value={data().lastSyncedAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </Show>
                        </p>
                        <Show when={data().tokenExpiresAt}>
                          <p>
                            Token expires{" "}
                            <TimeHoverCard
                              label="Token expires"
                              value={data().tokenExpiresAt}
                              display="local"
                              class="inline w-auto"
                            />
                          </p>
                        </Show>
                      </div>
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        User licences use each person's Apple Account when one is set on their page,
                        falling back to the directory email. The Apps &amp; Books view under
                        Applications shows who holds each seat and warns when assignments exceed
                        purchased seats. Disabled people and people removed from every granting
                        group are released by the scheduled sync.
                      </p>
                      <div class="flex flex-wrap gap-2">
                        <Button
                          variant="outline"
                          onClick={() => syncVpp.mutate()}
                          disabled={!writable() || syncVpp.isPending}
                        >
                          <RotateCcw class="size-4" />
                          {syncVpp.isPending ? "Syncing…" : "Sync licences"}
                        </Button>
                        <Button
                          variant="outline"
                          onClick={() => deleteVpp.mutate()}
                          disabled={!writable() || deleteVpp.isPending}
                        >
                          Remove token
                        </Button>
                      </div>
                      <Show when={data().lastError}>
                        <p class="rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                          {data().lastError}
                        </p>
                      </Show>
                      <Show when={(vppAssets.data?.assets.length ?? 0) > 0}>
                        <div class="rounded-lg border border-border">
                          <p class="border-b border-border px-3 py-2 text-xs font-medium text-foreground">
                            Licence pools
                          </p>
                          <ul class="divide-y divide-border">
                            <For each={vppAssets.data?.assets ?? []}>
                              {(asset) => (
                                <li class="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2">
                                  <span class="min-w-0 flex-1 truncate text-xs font-medium text-foreground">
                                    {asset.name}
                                  </span>
                                  <span class="text-xs tabular-nums text-muted-foreground">
                                    {asset.availableLicenses} available · {asset.assignedLicenses}{" "}
                                    assigned · {asset.totalLicenses} total
                                  </span>
                                  <Show when={asset.availableLicenses === 0}>
                                    <Chip tone="warning">No seats</Chip>
                                  </Show>
                                </li>
                              )}
                            </For>
                          </ul>
                        </div>
                      </Show>
                    </Show>
                    <form
                      class="space-y-3 border-t border-border pt-4"
                      onSubmit={(event) => {
                        event.preventDefault();
                        uploadVpp.mutate();
                      }}
                    >
                      <p class="text-xs leading-relaxed text-muted-foreground">
                        Upload the .vpptoken file from Apple Business Manager → Apps and Books. The
                        token is stored encrypted and never shown again.
                      </p>
                      <div class="flex flex-wrap items-center gap-2">
                        <Button
                          type="button"
                          variant="outline"
                          data-testid="vpp-token-file"
                          disabled={!writable()}
                          onClick={chooseVppFile}
                        >
                          Choose file
                        </Button>
                        <Show when={vppFileName()}>
                          <span class="min-w-0 break-all text-xs text-muted-foreground">
                            {vppFileName()}
                          </span>
                        </Show>
                      </div>
                      <ErrorText error={uploadVpp.error ?? syncVpp.error ?? deleteVpp.error} />
                      <Button
                        type="submit"
                        disabled={!writable() || uploadVpp.isPending || !vppContent()}
                      >
                        {uploadVpp.isPending ? "Validating…" : "Save Apps and Books token"}
                      </Button>
                    </form>
                  </>
                )}
              </Show>
            </div>
          </div>
        </Panel>
      </Show>

      <Show when={props.section === "apple"}>
        <ApplePushDeliveryPanel />
      </Show>

      <Show when={props.section === "windows"}>
        <Panel
          class="xl:col-span-2"
          title="Windows Autopilot"
          description="Register hardware hashes and publish deployment profiles through Microsoft Graph."
        >
          <QueryError error={autopilot.error} onRetry={() => void autopilot.refetch()} />
          <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
            <span class="inline-flex text-muted-foreground">
              <MonitorSmartphone class="size-4" />
            </span>
            <Show when={autopilot.data}>
              {(data) => (
                <Chip capitalize tone={data().configured ? "success" : "warning"}>
                  {data().configured ? "Connected to Microsoft Graph" : "Not configured"}
                </Chip>
              )}
            </Show>
            <Show when={autopilot.data?.azureTenantId}>
              <span class="break-all font-mono text-xs text-muted-foreground">
                {autopilot.data.azureTenantId}
              </span>
            </Show>
            <Show when={autopilot.data?.federatedEnrollment.enabled}>
              <Chip capitalize tone="neutral">
                Federated Entra enrollment
              </Chip>
            </Show>
          </div>

          <Show
            when={autopilot.data}
            fallback={
              <Show when={!autopilot.error}>
                <LoadingState class="mt-3" label="Loading Windows Autopilot…" size={16} />
              </Show>
            }
          >
            {(data) => (
              <>
                <Show when={!data().graphConfigured}>
                  <p class="mt-4 rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                    Windows Autopilot is not available on this deployment yet. Your Mattrax operator
                    needs to connect a Microsoft Graph application before profiles can be imported.
                  </p>
                </Show>
                <Show when={data().graphConfigured && !data().azureTenantId}>
                  <p class="mt-4 rounded-lg border border-warning/25 bg-warning/[0.06] p-3 text-xs leading-relaxed text-warning-foreground">
                    Connect Entra ID for this tenant in Settings → Identity. Autopilot imports and
                    profile assignment stay disabled until a tenant id is configured.
                  </p>
                </Show>

                <div class="mt-4 grid gap-2 rounded-lg border border-border bg-surface p-3 text-xs text-muted-foreground sm:grid-cols-3">
                  <p>
                    <span class="font-medium text-foreground">{data().deviceCount}</span> Autopilot
                    device{data().deviceCount === 1 ? "" : "s"} · {data().linkedDeviceCount} linked
                  </p>
                  <p>
                    <span class="font-medium text-foreground">{data().profileCount}</span>{" "}
                    deployment profile{data().profileCount === 1 ? "" : "s"}
                  </p>
                  <p>
                    <Show when={data().lastSyncedAt} fallback={<>Not synced yet</>}>
                      Last synced{" "}
                      <TimeHoverCard
                        label="Last synced"
                        value={data().lastSyncedAt}
                        display="local"
                        class="inline w-auto"
                      />
                    </Show>
                  </p>
                </div>

                <Show when={data().federatedEnrollment.enabled}>
                  <p class="mt-3 rounded-lg border border-border bg-surface p-3 text-xs leading-relaxed text-muted-foreground">
                    Windows discovery advertises <span class="font-mono">Federated</span> for this
                    tenant. Entra realm{" "}
                    <span class="break-all font-mono">{data().federatedEnrollment.realm}</span>;
                    policy and enrollment validate the Entra JWT against the tenant JWKS before
                    issuing a certificate.
                  </p>
                </Show>
                <Show when={data().consentUrl}>
                  <a
                    class="mt-3 inline-flex text-xs font-medium text-brand underline underline-offset-2 transition-colors hover:text-brand/80"
                    href={data().consentUrl!}
                    target="_blank"
                    rel="noreferrer"
                  >
                    Grant Microsoft Graph admin consent
                  </a>
                </Show>

                <div class="mt-5 grid gap-6 lg:grid-cols-2">
                  <div class="space-y-3 border-t border-border pt-4">
                    <div>
                      <p class="text-xs font-medium text-foreground">Import hardware hashes</p>
                      <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                        Paste the Intune Autopilot CSV (`Device Serial Number`, `Hardware Hash`,
                        optional `Group Tag`) or one `serial,hash` pair per line. At most 500 rows.
                      </p>
                    </div>
                    <textarea
                      class={textareaClass}
                      aria-label="Autopilot CSV import"
                      placeholder={
                        "Device Serial Number,Hardware Hash,Group Tag\nABC123,base64hash...,Engineering"
                      }
                      value={autopilotContent()}
                      onInput={(event) => setAutopilotContent(event.currentTarget.value)}
                    />
                    <div class="flex flex-wrap items-center gap-2">
                      <Button
                        type="button"
                        variant="outline"
                        disabled={!writable()}
                        onClick={chooseAutopilotFile}
                      >
                        Choose CSV
                      </Button>
                      <Show when={autopilotFileName()}>
                        <span class="min-w-0 break-all text-xs text-muted-foreground">
                          {autopilotFileName()}
                        </span>
                      </Show>
                      <Button
                        onClick={() => importAutopilot.mutate()}
                        disabled={
                          !writable() ||
                          importAutopilot.isPending ||
                          !autopilotContent().trim() ||
                          !data().configured
                        }
                      >
                        {importAutopilot.isPending ? "Importing…" : "Import hashes"}
                      </Button>
                      <Button
                        variant="outline"
                        onClick={() => syncAutopilot.mutate()}
                        disabled={!writable() || syncAutopilot.isPending || !data().configured}
                      >
                        <RotateCcw class="size-4" />
                        {syncAutopilot.isPending ? "Syncing…" : "Sync from Graph"}
                      </Button>
                    </div>
                    <Show when={importAutopilot.data}>
                      {(result) => (
                        <div class="space-y-1 text-xs">
                          <p class="text-muted-foreground">
                            Imported {result().imported} device
                            {result().imported === 1 ? "" : "s"}
                            {result().skipped
                              ? ` · ${result().skipped} duplicate/over-limit rows`
                              : ""}
                          </p>
                          <Show when={result().errors.length}>
                            <ul class="max-h-28 list-disc overflow-auto pl-5 text-destructive">
                              <For each={result().errors}>{(error) => <li>{error}</li>}</For>
                            </ul>
                          </Show>
                        </div>
                      )}
                    </Show>
                    <ErrorText
                      error={
                        importAutopilot.error ?? syncAutopilot.error ?? deleteAutopilotDevice.error
                      }
                    />
                  </div>

                  <div class="space-y-3 border-t border-border pt-4">
                    <div class="flex items-center justify-between gap-2">
                      <p class="text-xs font-medium text-foreground">
                        {editingProfileId()
                          ? "Edit deployment profile"
                          : "Create deployment profile"}
                      </p>
                      <Show when={editingProfileId()}>
                        <Button variant="ghost" size="sm" onClick={resetProfileForm}>
                          Cancel
                        </Button>
                      </Show>
                    </div>
                    <form
                      class="space-y-3"
                      onSubmit={(event) => {
                        event.preventDefault();
                        saveAutopilotProfile.mutate();
                      }}
                    >
                      <Field label="Name">
                        <Input
                          required
                          value={profileName()}
                          onInput={(event) => setProfileName(event.currentTarget.value)}
                        />
                      </Field>
                      <Field label="Description (optional)">
                        <Input
                          value={profileDescription()}
                          onInput={(event) => setProfileDescription(event.currentTarget.value)}
                        />
                      </Field>
                      <div class="grid gap-3 sm:grid-cols-2">
                        <Field label="Deployment mode">
                          <NativeSelect
                            value={profileMode()}
                            onChange={(event) => {
                              const value = Option.getOrUndefined(
                                Schema.decodeUnknownOption(
                                  Schema.Literals([
                                    "userDriven",
                                    "selfDeploying",
                                    "preProvisioned",
                                  ]),
                                )(event.currentTarget.value),
                              );

                              if (value !== undefined) setProfileMode(value);
                            }}
                          >
                            <option value="userDriven">User driven</option>
                            <option value="selfDeploying">Self deploying</option>
                            <option value="preProvisioned">Pre-provisioned</option>
                          </NativeSelect>
                        </Field>
                        <Field label="Join type">
                          <NativeSelect
                            value={profileJoinType()}
                            onChange={(event) => {
                              const value = Option.getOrUndefined(
                                Schema.decodeUnknownOption(
                                  Schema.Literals([
                                    "azureADJoin",
                                    "azureADJoinUsingDeviceAuth",
                                    "hybridAzureADJoin",
                                  ]),
                                )(event.currentTarget.value),
                              );

                              if (value !== undefined) setProfileJoinType(value);
                            }}
                          >
                            <option value="azureADJoin">Entra join (user)</option>
                            <option value="azureADJoinUsingDeviceAuth">
                              Entra join (device auth)
                            </option>
                            <option value="hybridAzureADJoin">Hybrid Entra join</option>
                          </NativeSelect>
                        </Field>
                      </div>
                      <div class="grid gap-3 sm:grid-cols-2">
                        <Field label="Device name template">
                          <Input
                            placeholder="DESKTOP-%SERIAL%"
                            value={profileNameTemplate()}
                            onInput={(event) => setProfileNameTemplate(event.currentTarget.value)}
                          />
                        </Field>
                        <Field label="Locale">
                          <Input
                            placeholder="en-US"
                            value={profileLocale()}
                            onInput={(event) => setProfileLocale(event.currentTarget.value)}
                          />
                        </Field>
                      </div>
                      <div class="grid gap-3 sm:grid-cols-2">
                        <Field label="Timezone">
                          <Input
                            placeholder="Australia/Sydney"
                            value={profileTimezone()}
                            onInput={(event) => setProfileTimezone(event.currentTarget.value)}
                          />
                        </Field>
                        <Field label="Assigned Entra group id">
                          <Input
                            placeholder="00000000-0000-0000-0000-000000000000"
                            value={profileGroupId()}
                            onInput={(event) => setProfileGroupId(event.currentTarget.value)}
                          />
                        </Field>
                      </div>
                      <label class="flex items-center gap-2 text-xs text-muted-foreground">
                        <Checkbox
                          checked={profileDevicePreparation()}
                          onCheckedChange={(checked) =>
                            setProfileDevicePreparation(checked === true)
                          }
                        />
                        Enable device preparation (pre-provisioning)
                      </label>
                      <ErrorText
                        error={saveAutopilotProfile.error ?? assignAutopilotProfile.error}
                      />
                      <Button
                        type="submit"
                        disabled={
                          !writable() || saveAutopilotProfile.isPending || !profileName().trim()
                        }
                      >
                        {saveAutopilotProfile.isPending
                          ? "Saving…"
                          : editingProfileId()
                            ? "Update profile"
                            : "Create profile"}
                      </Button>
                    </form>
                  </div>
                </div>

                <div class="mt-5 border-t border-border pt-4">
                  <p class="text-xs font-medium text-foreground">Autopilot devices</p>
                  <QueryError
                    class="mt-3"
                    error={autopilotDevices.error}
                    onRetry={() => void autopilotDevices.refetch()}
                  />
                  <Show
                    when={(autopilotDevices.data?.devices.length ?? 0) > 0}
                    fallback={
                      <Show when={!autopilotDevices.error}>
                        <p class="mt-2 text-xs text-muted-foreground">
                          No Autopilot devices yet. Import hardware hashes or sync from Graph.
                        </p>
                      </Show>
                    }
                  >
                    <div class="mt-3 overflow-x-auto rounded-lg border border-border">
                      <table class="w-full min-w-168 text-left text-xs">
                        <thead class="border-b border-border bg-surface text-xs uppercase tracking-widest text-muted-foreground">
                          <tr>
                            <th class="px-3 py-2 font-medium">Serial</th>
                            <th class="px-3 py-2 font-medium">Group tag</th>
                            <th class="px-3 py-2 font-medium">Profile</th>
                            <th class="px-3 py-2 font-medium">Enrollment</th>
                            <th class="px-3 py-2 font-medium">Device</th>
                            <th class="px-3 py-2 font-medium" />
                          </tr>
                        </thead>
                        <tbody class="divide-y divide-border">
                          <For each={autopilotDevices.data?.devices ?? []}>
                            {(device) => (
                              <tr class="transition-colors hover:bg-hover">
                                <td class="px-3 py-2 font-mono text-xs">{device.serial}</td>
                                <td class="px-3 py-2 text-muted-foreground">
                                  {device.groupTag ?? "—"}
                                </td>
                                <td class="px-3 py-2 text-muted-foreground">
                                  {device.profileStatus}
                                </td>
                                <td class="px-3 py-2 text-muted-foreground">
                                  {device.enrollmentState}
                                </td>
                                <td class="px-3 py-2">
                                  {device.deviceId ? (
                                    <a
                                      class="text-brand underline underline-offset-2 transition-colors hover:text-brand/80"
                                      href={`/t/${params.tenantId}/devices/${device.deviceId}`}
                                    >
                                      Linked
                                    </a>
                                  ) : (
                                    <span class="text-muted-foreground">—</span>
                                  )}
                                </td>
                                <td class="px-3 py-2 text-right">
                                  <Button
                                    variant="ghost"
                                    size="sm"
                                    disabled={!writable() || deleteAutopilotDevice.isPending}
                                    onClick={() => deleteAutopilotDevice.mutate(device.serial)}
                                  >
                                    Remove
                                  </Button>
                                </td>
                              </tr>
                            )}
                          </For>
                        </tbody>
                      </table>
                    </div>
                  </Show>
                </div>

                <div class="mt-5 border-t border-border pt-4">
                  <p class="text-xs font-medium text-foreground">Deployment profiles</p>
                  <QueryError
                    class="mt-3"
                    error={autopilotProfiles.error}
                    onRetry={() => void autopilotProfiles.refetch()}
                  />
                  <Show
                    when={(autopilotProfiles.data?.profiles.length ?? 0) > 0}
                    fallback={
                      <Show when={!autopilotProfiles.error}>
                        <p class="mt-2 text-xs text-muted-foreground">
                          No profiles yet. Create one above, then assign it to an Entra group.
                        </p>
                      </Show>
                    }
                  >
                    <div class="mt-3 space-y-3">
                      <For each={autopilotProfiles.data?.profiles ?? []}>
                        {(profile) => (
                          <AutopilotProfileRow
                            profile={profile}
                            onEdit={() => {
                              setEditingProfileId(profile.id);
                              setProfileName(profile.name);
                              setProfileDescription(profile.description ?? "");
                              setProfileMode(profile.deploymentMode);
                              setProfileJoinType(profile.joinType);
                              setProfileNameTemplate(profile.deviceNameTemplate ?? "");
                              setProfileLocale(profile.locale ?? "");
                              setProfileTimezone(profile.timezone ?? "");
                              setProfileDevicePreparation(profile.enableDevicePreparation);
                              setProfileGroupId(profile.assignedGroupId ?? "");
                            }}
                            onAssign={(groupId) =>
                              assignAutopilotProfile.mutate({ profileId: profile.id, groupId })
                            }
                            assigning={assignAutopilotProfile.isPending}
                            readOnly={!writable()}
                          />
                        )}
                      </For>
                    </div>
                  </Show>
                </div>
              </>
            )}
          </Show>
        </Panel>
      </Show>

      <Show when={props.section === "windows"}>
        <WindowsDeliveryPanel />
      </Show>
    </div>
  );
}

function AutopilotProfileRow(props: {
  profile: AutopilotProfileInfo;
  onEdit: () => void;
  onAssign: (groupId: string) => void;
  assigning: boolean;
  readOnly?: boolean;
}) {
  const [groupId, setGroupId] = createSignal(props.profile.assignedGroupId ?? "");

  return (
    <div class="rounded-lg border border-border bg-surface p-3">
      <div class="flex flex-wrap items-center gap-2">
        <p class="text-xs font-medium text-foreground">{props.profile.name}</p>
        <Chip capitalize tone={props.profile.status === "active" ? "success" : "neutral"}>
          {props.profile.status}
        </Chip>
        <span class="text-xs text-muted-foreground">
          {props.profile.deploymentMode} · {props.profile.joinType}
        </span>
        <Button
          variant="ghost"
          size="sm"
          class="ml-auto"
          disabled={props.readOnly}
          onClick={props.onEdit}
        >
          Edit
        </Button>
      </div>
      <Show when={props.profile.description}>
        <p class="mt-1 text-xs text-muted-foreground">{props.profile.description}</p>
      </Show>
      <div class="mt-3 flex flex-wrap items-center gap-2">
        <Input
          class="w-full sm:max-w-xs"
          placeholder="Entra group id"
          value={groupId()}
          onInput={(event) => setGroupId(event.currentTarget.value)}
        />
        <Button
          variant="outline"
          size="sm"
          disabled={props.readOnly || props.assigning || !groupId().trim()}
          onClick={() => props.onAssign(groupId().trim())}
        >
          Assign to group
        </Button>
        <Show when={props.profile.assignedGroupId}>
          <span class="break-all font-mono text-xs text-muted-foreground">
            {props.profile.assignedGroupId}
          </span>
        </Show>
      </div>
    </div>
  );
}

function Step(props: { index: number; active: boolean; title: string; body: string }) {
  return (
    <li class="rounded-lg border border-border bg-surface p-3.5">
      <span
        class={cn(
          "flex size-6 items-center justify-center rounded-full text-xs font-semibold",
          props.active ? "bg-primary text-primary-foreground" : "bg-hover text-muted-foreground",
        )}
      >
        {props.index}
      </span>
      <p class="mt-3 text-xs font-medium text-foreground">{props.title}</p>
      <p class="mt-1 text-xs leading-relaxed text-muted-foreground">{props.body}</p>
    </li>
  );
}
