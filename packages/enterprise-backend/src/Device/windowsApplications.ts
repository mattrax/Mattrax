import { and, asc, eq, inArray } from "drizzle-orm";
import { Effect, Option, Schema } from "effect";
import type { HttpClient } from "effect/http";
import { recordApplicationInstall, schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  ACTIVE_COMMAND_STATUSES,
  COMMAND_EXPIRED_DETAIL,
  DEVICE_COMMAND_ACTIVE_LIMIT,
  RECONCILED_RESULT_STATUS,
  WINDOWS_AGENT_APPLICATION_REQUEST_TYPES,
  SYSTEM_AUDIT_ACTIONS,
  isWindowsAgentApplicationRequest,
  planCommandDeliveryBatch,
  writeSystemAudit,
} from "@mattrax/mdm-core";
import {
  WindowsAppAgentSyncResponse,
  WindowsAppCommandPayload,
  WindowsAppOutcome,
  WindowsAppResultRequest,
  WindowsAppResultResponse,
} from "@mattrax/enterprise-domain";
import type { WindowsAppAgentCommand, WindowsDetectionRule } from "@mattrax/enterprise-domain";

/**
 * Windows application install delivery over OMA-DM.
 *
 * The `EnterpriseDesktopAppManagement` CSP (Windows 10 1511+) installs an MSI
 * from a URL. Windows MDM has no equivalent of the Intune Management Extension,
 * so an `.exe` or `.intunewin` cannot be installed this way; callers report that
 * instead of queueing an install that can never complete.
 *
 * Status is reported twice: the SyncML `Exec` result carries the msiexec HRESULT
 * and the daily `EnterpriseDesktopAppManagement/MSI?list=StructData` inventory
 * shows the resulting product and managed state.
 */

const MSI_PRODUCT_CODE = /^\{?[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\}?$/i;

export const MSI_INSTALL_LOCURI_PREFIX = "./Device/Vendor/MSFT/EnterpriseDesktopAppManagement/MSI";

/** Whether a catalogue entry's package id is an MSI ProductCode. */
export const isMsiProductCode = (value: string | null | undefined): boolean =>
  Boolean(value?.trim()) && MSI_PRODUCT_CODE.test(value!.trim());

/** Normalise a ProductCode to the `{UPPERCASE-GUID}` form the CSP uses. */
export const normalizeMsiProductCode = (value: string): string => {
  const trimmed = value.trim();

  return trimmed.startsWith("{") ? trimmed.toUpperCase() : `{${trimmed.toUpperCase()}}`;
};

/**
 * Whether the catalogue entry describes an MSI.
 *
 * An explicit non-MSI file name wins over the URL (a signed redirect can hide
 * the extension), and a missing file name falls back to the installer path.
 */
export const isMsiInstaller = (input: {
  readonly fileName?: string | null;
  readonly contentType?: string | null;
  readonly installerUrl?: string | null;
}): boolean => {
  const fileName = input.fileName?.trim().toLowerCase() ?? "";

  if (fileName.endsWith(".msi")) return true;

  if (fileName.length > 0) return false;

  if (input.contentType === "application/x-msi") return true;

  const installerUrl = input.installerUrl?.trim();

  if (!installerUrl) return false;

  try {
    return /\.msi$/i.test(new URL(installerUrl).pathname);
  } catch {
    return false;
  }
};

const xmlEscape = (value: string) =>
  value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");

/** The `DownloadInstall` XML job accepted by the EnterpriseDesktopAppManagement CSP. */
export const buildMsiInstallJob = (input: {
  readonly appId: string;
  readonly version: string;
  readonly url: string;
  readonly sha256?: string | null;
}): string => {
  const validation = input.sha256
    ? `<Validation><FileHash>${xmlEscape(input.sha256.toUpperCase())}</FileHash></Validation>`
    : "";

  return `<?xml version="1.0" encoding="utf-8"?>
<MsiInstallJob id="${xmlEscape(input.appId)}">
  <Product Version="${xmlEscape(input.version || "1.0.0")}">
    <Download>
      <ContentURLList>
        <ContentURL>${xmlEscape(input.url)}</ContentURL>
      </ContentURLList>
    </Download>
    ${validation}
    <Enforcement>
      <CommandLine>/quiet /norestart</CommandLine>
      <TimeOut>60</TimeOut>
      <RetryCount>3</RetryCount>
      <RetryInterval>5</RetryInterval>
    </Enforcement>
  </Product>
</MsiInstallJob>`;
};

export type WindowsMsiInstallPayload = {
  readonly kind: "Exec";
  readonly locURI: string;
  readonly data: string;
  readonly format: "xml";
};

/** SyncML `Exec` payload for an MSI install. */
export const windowsMsiInstallPayload = (input: {
  readonly appId: string;
  readonly productId: string;
  readonly version: string;
  readonly url: string;
  readonly sha256?: string | null;
}): WindowsMsiInstallPayload => ({
  kind: "Exec",
  locURI: `${MSI_INSTALL_LOCURI_PREFIX}/${encodeURIComponent(
    normalizeMsiProductCode(input.productId),
  )}/DownloadInstall`,
  data: buildMsiInstallJob(input),
  format: "xml",
});

export type WindowsMsiUninstallPayload = {
  readonly kind: "Exec";
  readonly locURI: string;
  readonly data: string;
  readonly format: "chr";
};

export type WindowsPackageKind = "msi" | "msix" | "appx" | "store" | "win32";

/**
 * Package family name: `Name_PublisherId`, where the publisher id is the
 * 13-character base32 hash Windows assigns. Store and MSIX CSP nodes are keyed
 * by it, so a product id or plain display name is not enough.
 */
const PACKAGE_FAMILY_NAME = /^.+_[a-z0-9]{13}$/;

export const isWindowsPackageFamilyName = (value: string | null | undefined): boolean =>
  Boolean(value?.trim()) && PACKAGE_FAMILY_NAME.test(value!.trim());

/**
 * The Windows package kind an installer uses.
 *
 * An explicit `windowsKind` wins. Older rows have no column, so the source and
 * file name are used instead: a Store source is a Store app, and a known
 * extension identifies the artefact. Unknown kinds are left undefined so the
 * caller can report that rather than guessing an install command.
 */
export const windowsPackageKindFor = (input: {
  readonly windowsKind?: string | null;
  readonly source?: string | null;
  readonly fileName?: string | null;
  readonly contentType?: string | null;
  readonly installerUrl?: string | null;
  readonly bundleId?: string | null;
}): WindowsPackageKind | undefined => {
  const explicit = input.windowsKind?.trim().toLowerCase();

  if (
    explicit === "msi" ||
    explicit === "msix" ||
    explicit === "appx" ||
    explicit === "store" ||
    explicit === "win32"
  )
    return explicit;

  if (input.source === "store") return "store";

  const fileName = input.fileName?.trim().toLowerCase() ?? "";

  if (fileName.endsWith(".msi")) return "msi";
  if (fileName.endsWith(".msix") || fileName.endsWith(".msixbundle")) return "msix";
  if (fileName.endsWith(".appx") || fileName.endsWith(".appxbundle")) return "appx";
  if (fileName.endsWith(".intunewin") || fileName.endsWith(".exe")) return "win32";

  const contentType = input.contentType?.trim().toLowerCase() ?? "";

  if (contentType === "application/x-msi") return "msi";
  if (contentType.includes("msix")) return "msix";
  if (contentType.includes("appx")) return "appx";

  const installerUrl = input.installerUrl?.trim();

  if (installerUrl) {
    const path = (() => {
      try {
        return new URL(installerUrl).pathname.toLowerCase();
      } catch {
        return installerUrl.toLowerCase();
      }
    })();

    if (path.endsWith(".msi")) return "msi";
    if (path.endsWith(".msix") || path.endsWith(".msixbundle")) return "msix";
    if (path.endsWith(".appx") || path.endsWith(".appxbundle")) return "appx";
    if (path.endsWith(".intunewin") || path.endsWith(".exe")) return "win32";
  }

  if (isMsiProductCode(input.bundleId)) return "msi";

  return undefined;
};

/** Whether Windows MDM can deliver this package kind directly. */
export const windowsPackageKindUnsupportedReason = (
  kind: WindowsPackageKind | undefined,
): string | undefined => {
  if (!kind)
    return "This Windows installer has no recognised package type. Use an .msi, .msix/.appx, Microsoft Store package family name, or a Win32 entry with install commands.";

  return undefined;
};

export type WindowsPackagePayload = {
  readonly kind: "Add" | "Exec" | "Delete";
  readonly locURI: string;
  readonly data: string;
  readonly format: "xml" | "chr";
};

export const WINDOWS_MODERN_APP_INSTALLATION_PREFIX =
  "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation";

export const WINDOWS_MODERN_APP_MANAGEMENT_PREFIX =
  "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppManagement";

const modernAppScope = (context: "system" | "user" | null | undefined) =>
  context === "user" ? "./User" : "./Device";

/** The `HostedInstall` XML for an MSIX/AppX package and its dependencies. */
export const buildMsixHostedInstallXml = (input: {
  readonly packageUri: string;
  readonly dependencies?: ReadonlyArray<string>;
  readonly userContext?: boolean;
}): string => {
  const dependencies = (input.dependencies ?? []).filter((url) => url.trim().length > 0);

  const dependencyXml =
    dependencies.length > 0
      ? `
    <Dependencies>
${dependencies
  .map((url) => `      <Dependency PackageUri="${xmlEscape(url.trim())}" />`)
  .join("\n")}
    </Dependencies>`
      : "";

  // DeploymentOptions is documented for the user context only. The value here
  // is the package's default; ForceUpdateToAnyVersion et al. stay opt-in so an
  // install never silently downgrades a user's app.
  const deploymentOptions = input.userContext ? ' DeploymentOptions="0"' : "";

  return `<?xml version="1.0" encoding="utf-8"?>
<Application PackageUri="${xmlEscape(input.packageUri)}"${deploymentOptions}>${dependencyXml}
</Application>`;
};

/**
 * SyncML commands for an MSIX/AppX install.
 *
 * The CSP requires an `Add` of the package family node before `HostedInstall`;
 * the Add is what lets Windows remove the package at unenrollment. Both are
 * returned so the caller queues them in order.
 */
export const windowsMsixInstallPayloads = (input: {
  readonly packageFamilyName: string;
  readonly packageUri: string;
  readonly dependencies?: ReadonlyArray<string>;
  readonly context?: "system" | "user" | null;
}): ReadonlyArray<WindowsPackagePayload> => {
  const scope = modernAppScope(input.context);
  const pfn = input.packageFamilyName.trim();

  return [
    {
      kind: "Add",
      locURI: `${scope}/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/${encodeURIComponent(
        pfn,
      )}`,
      data: "",
      format: "chr",
    },
    {
      kind: "Exec",
      locURI: `${scope}/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/${encodeURIComponent(
        pfn,
      )}/HostedInstall`,
      data: buildMsixHostedInstallXml({
        packageUri: input.packageUri,
        dependencies: input.dependencies,
        userContext: input.context === "user",
      }),
      format: "xml",
    },
  ];
};

/** Delete the packaged app from the origin node the CSP inventories it under. */
export const windowsMsixUninstallPayload = (input: {
  readonly packageFamilyName: string;
  readonly kind: "msix" | "appx";
  readonly context?: "system" | "user" | null;
}): WindowsPackagePayload => {
  const scope = modernAppScope(input.context);

  return {
    kind: "Delete",
    locURI: `${scope}/Vendor/MSFT/EnterpriseModernAppManagement/AppManagement/nonStore/${encodeURIComponent(
      input.packageFamilyName.trim(),
    )}`,
    data: "",
    format: "chr",
  };
};

/**
 * `StoreInstall` takes no body: the package family name in the node is the app
 * and its Store licence. Windows installs it in the background and reports the
 * outcome through the AppInstallation status nodes.
 */
export const windowsStoreInstallPayload = (input: {
  readonly packageFamilyName: string;
  readonly context?: "system" | "user" | null;
}): WindowsPackagePayload => {
  const scope = modernAppScope(input.context);

  return {
    kind: "Exec",
    locURI: `${scope}/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/${encodeURIComponent(
      input.packageFamilyName.trim(),
    )}/StoreInstall`,
    data: "",
    format: "xml",
  };
};

export const windowsStoreUninstallPayload = (input: {
  readonly packageFamilyName: string;
  readonly context?: "system" | "user" | null;
}): WindowsPackagePayload => {
  const scope = modernAppScope(input.context);

  return {
    kind: "Delete",
    locURI: `${scope}/Vendor/MSFT/EnterpriseModernAppManagement/AppManagement/AppStore/${encodeURIComponent(
      input.packageFamilyName.trim(),
    )}`,
    data: "",
    format: "chr",
  };
};

/**
 * SyncML `Exec` payload for an MSI uninstall.
 *
 * The CSP `Uninstall` node runs msiexec with the supplied command line; there
 * is no XML job. `/quiet /norestart` matches the install enforcement, but a
 * package whose MSI lacks a silent uninstall sequence is still reported by the
 * device as failed rather than assumed to work.
 */
export const windowsMsiUninstallPayload = (input: {
  readonly productId: string;
}): WindowsMsiUninstallPayload => ({
  kind: "Exec",
  locURI: `${MSI_INSTALL_LOCURI_PREFIX}/${encodeURIComponent(
    normalizeMsiProductCode(input.productId),
  )}/Uninstall`,
  data: "/quiet /norestart",
  format: "chr",
});

/**
 * Capability the agent records on a device when it first polls. Without it the
 * server does not queue Win32 work: a device with no provisioned agent would
 * otherwise report "queued" and expire 24 hours later.
 */
export const WINDOWS_AGENT_CAPABILITY = "mattraxd";

export const deviceHasWindowsAgent = (device: { readonly capabilities?: unknown }): boolean =>
  Array.isArray(device.capabilities) &&
  device.capabilities.some(
    (value) => typeof value === "string" && value === WINDOWS_AGENT_CAPABILITY,
  );

/** The installer kind a catalogue deployment maps to. */
export const windowsKindForCatalogueKind = (kind: string): WindowsPackageKind | undefined => {
  switch (kind) {
    case "windows-msi":
      return "msi";
    case "windows-msix":
      return "msix";
    case "windows-store":
      return "store";
    case "windows-exe":
      return "win32";
    default:
      return undefined;
  }
};

/**
 * Build the payload for a Win32 install or uninstall.
 *
 * The package is fetched by the agent, so an install needs an absolute HTTPS
 * URL and its SHA-256. The registry/command context is always `system`: v1
 * does not run a per-user install in a user's session, and pretending to would
 * leave the app in a profile the inventory never sees.
 */
export const windowsWin32CommandPayload = (input: {
  readonly kind: "install" | "uninstall";
  readonly applicationId: string;
  readonly installerId?: string | null;
  readonly name: string;
  readonly bundleId: string;
  readonly version?: string | null;
  readonly url?: string | null;
  readonly sha256?: string | null;
  readonly fileName?: string | null;
  readonly command: string;
  readonly workingDirectory?: string | null;
  readonly successReturnCodes?: ReadonlyArray<number> | null;
  readonly rebootReturnCodes?: ReadonlyArray<number> | null;
  readonly detectionRules?: ReadonlyArray<WindowsDetectionRule> | null;
  readonly timeoutSeconds?: number | null;
}): WindowsAppCommandPayload => {
  const rules = (input.detectionRules ?? []).flatMap((rule) => {
    const normalised: WindowsDetectionRule = {
      type: rule.type,
      ...(rule.path?.trim() ? { path: rule.path.trim() } : {}),
      ...(rule.key?.trim() ? { key: rule.key.trim() } : {}),
      ...(rule.valueName?.trim() ? { valueName: rule.valueName.trim() } : {}),
      ...(rule.productCode?.trim() ? { productCode: rule.productCode.trim() } : {}),
      ...(rule.exists === null || rule.exists === undefined ? {} : { exists: rule.exists }),
      ...(rule.equals?.trim() ? { equals: rule.equals.trim() } : {}),
      ...(rule.version?.trim() ? { version: rule.version.trim() } : {}),
    };

    return [normalised];
  });

  const success = (input.successReturnCodes ?? [0]).filter((code) => Number.isSafeInteger(code));
  const reboot = (input.rebootReturnCodes ?? [3010]).filter((code) => Number.isSafeInteger(code));

  return {
    kind: input.kind,
    applicationId: input.applicationId,
    installerId: input.installerId?.trim() || null,
    name: input.name,
    bundleId: input.bundleId,
    version: input.version?.trim() || null,
    ...(input.kind === "install"
      ? {
          url: input.url?.trim() || null,
          sha256: input.sha256?.trim().toLowerCase() || null,
          fileName: input.fileName?.trim() || null,
        }
      : {}),
    command: input.command,
    workingDirectory: input.workingDirectory?.trim() || null,
    successExitCodes: success.length > 0 ? success : [0],
    rebootExitCodes: reboot.length > 0 ? reboot : [3010],
    detectionRules: rules,
    context: "system" as const,
    // An installer is allowed a generous but bounded wall clock; the server's
    // command budget still expires a device that never reports back.
    timeoutSeconds:
      input.timeoutSeconds && input.timeoutSeconds > 0
        ? Math.min(Math.trunc(input.timeoutSeconds), 4 * 60 * 60)
        : 60 * 60,
  };
};

/** Why a Win32 command payload cannot be queued, or undefined when it can. */
export const windowsWin32PayloadProblem = (input: {
  readonly kind: "install" | "uninstall";
  readonly url?: string | null;
  readonly sha256?: string | null;
  readonly command: string;
  readonly detectionRules?: ReadonlyArray<WindowsDetectionRule> | null;
}): string | undefined => {
  if (!input.command.trim()) return "A Win32 command needs a command line.";

  for (const rule of input.detectionRules ?? []) {
    if (rule.type === "file" && !rule.path?.trim()) return "A file detection rule needs a path.";

    if (rule.type === "registry" && !rule.key?.trim())
      return "A registry detection rule needs a registry key.";

    if (rule.type === "msi" && !isMsiProductCode(rule.productCode))
      return "An MSI detection rule needs a valid ProductCode GUID.";
  }

  if (input.kind === "install") {
    const url = input.url?.trim();

    if (!url) return "A Win32 install needs a package URL.";

    try {
      if (new URL(url).protocol !== "https:")
        return "A Win32 package URL must be an absolute HTTPS URL.";
    } catch {
      return "A Win32 package URL must be an absolute HTTPS URL.";
    }

    if (!/^[0-9a-f]{64}$/i.test(input.sha256?.trim() ?? ""))
      return "A Win32 package needs its SHA-256 so the agent can verify the download.";
  }

  return undefined;
};

const WIN32_RESULT_DETAIL_LIMIT = 2_000;

const boundedDetail = (value: string | null | undefined): string | null => {
  const trimmed = value?.replaceAll(/\s+/g, " ").trim();

  return trimmed ? trimmed.slice(0, WIN32_RESULT_DETAIL_LIMIT) : null;
};

const payloadOf = (value: Schema.Json | null | undefined): WindowsAppCommandPayload | undefined => {
  const decoded = Schema.decodeUnknownOption(WindowsAppCommandPayload)(value);

  return Option.isSome(decoded) ? decoded.value : undefined;
};

const resultDetailFor = (input: WindowsAppResultRequest): string | null =>
  boundedDetail(
    [
      input.detail,
      input.exitCode !== null && input.exitCode !== undefined ? `exit ${input.exitCode}` : null,
      input.rebootRequired ? "reboot required" : null,
      input.stderr?.trim() ? input.stderr : null,
      input.stdout?.trim() ? input.stdout : null,
    ]
      .filter((part): part is string => Boolean(part))
      .join(" · "),
  );

const detectionSummary = (input: WindowsAppResultRequest): string | null => {
  const parts = input.detection.map(
    (rule) => `${rule.rule}: ${rule.detected ? "detected" : "not detected"}`,
  );

  return parts.length > 0 ? boundedDetail(parts.join("; ")) : null;
};

/**
 * Pending Win32 install/uninstall commands for one device.
 *
 * These are ordinary `device_command` rows, so de-duplication, expiry and
 * audit are shared with every other command. They are excluded from SyncML
 * delivery because Windows MDM cannot execute them; the agent polls here and
 * acknowledges each row as it is handed out.
 */
export const windowsAgentApplicationCommands = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
  now: Date,
): Effect.Effect<WindowsAppAgentSyncResponse, unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select()
      .from(schema.deviceCommand)
      .where(
        and(
          eq(schema.deviceCommand.organizationId, organizationId),
          eq(schema.deviceCommand.deviceId, deviceId),
          inArray(schema.deviceCommand.status, [...ACTIVE_COMMAND_STATUSES]),
          // Filter in SQL so a busy device's unrelated commands cannot push a
          // Win32 command past the 100-row active limit.
          inArray(schema.deviceCommand.requestType, [...WINDOWS_AGENT_APPLICATION_REQUEST_TYPES]),
        ),
      )
      .orderBy(asc(schema.deviceCommand.createdAt))
      .limit(DEVICE_COMMAND_ACTIVE_LIMIT);

    const plan = planCommandDeliveryBatch(rows, now);

    if (plan.expire.length > 0)
      yield* db
        .update(schema.deviceCommand)
        .set({
          status: "expired",
          dedupeKey: null,
          resultStatus: RECONCILED_RESULT_STATUS,
          resultDetail: COMMAND_EXPIRED_DETAIL,
          updatedAt: now,
        })
        .where(inArray(schema.deviceCommand.id, [...plan.expire]));

    if (plan.requeue.length > 0)
      yield* db
        .update(schema.deviceCommand)
        .set({ status: "queued", updatedAt: now })
        .where(inArray(schema.deviceCommand.id, [...plan.requeue]));

    const commands: Array<WindowsAppAgentCommand> = [];

    for (const row of plan.deliver) {
      const payload = payloadOf(row.payload);

      if (!payload) {
        yield* db
          .update(schema.deviceCommand)
          .set({
            status: "failed",
            dedupeKey: null,
            resultStatus: "unreadable_payload",
            resultDetail: "The queued Win32 command payload is unreadable.",
            updatedAt: now,
          })
          .where(eq(schema.deviceCommand.id, row.id));
        continue;
      }

      commands.push({ ...payload, commandId: row.id });

      yield* db
        .update(schema.deviceCommand)
        .set({ status: "sent", updatedAt: now })
        .where(eq(schema.deviceCommand.id, row.id));
    }

    return { commands };
  });

/** The terminal outcome a duplicate report should echo back. */
const terminalOutcome = (row: {
  readonly requestType: string;
  readonly resultStatus: string | null;
}): WindowsAppOutcome => {
  if (row.resultStatus === "installed") return "installed";
  if (row.resultStatus === "removed") return "removed";
  if (row.resultStatus === "pending_reboot") return "pending-reboot";

  return "failed";
};

/**
 * Record one agent result against its command, the application provenance and
 * the device timeline.
 *
 * The agent is authenticated as a device, but the result is still bounded and
 * re-derived here: a compromised device must not be able to mark an arbitrary
 * application installed, write an oversized detail or double-count a retry.
 */
export const recordWindowsAgentApplicationResult = (
  db: EnterpriseDb,
  device: { readonly id: string; readonly organizationId: string },
  input: WindowsAppResultRequest,
  now: Date,
): Effect.Effect<
  WindowsAppResultResponse | { readonly problem: string },
  unknown,
  HttpClient.HttpClient
> =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select()
      .from(schema.deviceCommand)
      .where(
        and(
          eq(schema.deviceCommand.id, input.commandId),
          eq(schema.deviceCommand.deviceId, device.id),
          eq(schema.deviceCommand.organizationId, device.organizationId),
        ),
      )
      .limit(1);

    if (!row) return { problem: "The command does not belong to this device." };

    if (!isWindowsAgentApplicationRequest(row.requestType))
      return { problem: "This command is not a Windows application command." };

    const payload = payloadOf(row.payload);

    if (!payload) return { problem: "The queued command payload is unreadable." };

    if (payload.applicationId !== input.applicationId || payload.kind !== input.kind)
      return { problem: "The result does not match the queued command." };

    if (row.status === "succeeded" || row.status === "failed") {
      return {
        status: "ok" as const,
        duplicate: true,
        outcome: terminalOutcome(row),
      };
    }

    const detail = resultDetailFor(input);
    const detection = detectionSummary(input);

    // A reboot code before the detection rules can observe the install is an
    // accepted success, not a failure and not a retry: 3010 means the installer
    // finished its work. Marking it succeeded keeps the command out of the
    // delivery planner (a deferred row would re-run the installer every retry
    // window) and records provenance; a later inventory reconciles the version.
    if (input.outcome === "pending-reboot") {
      yield* db
        .update(schema.deviceCommand)
        .set({
          status: "succeeded",
          dedupeKey: null,
          resultStatus: "pending_reboot",
          resultDetail:
            detail ??
            "The installer requested a reboot. The command is accepted; detection and version are reconciled after the reboot.",
          updatedAt: now,
        })
        .where(eq(schema.deviceCommand.id, row.id));

      yield* recordApplicationInstall(db, {
        organizationId: device.organizationId,
        deviceId: device.id,
        applicationId: payload.applicationId,
        installerId: payload.installerId ?? null,
        platform: "win",
        bundleId: payload.bundleId,
        at: now,
      });

      const version = input.version?.trim() || payload.version;

      yield* db
        .insert(schema.deviceApplication)
        .values({
          deviceId: device.id,
          organizationId: device.organizationId,
          bundleId: payload.bundleId,
          name: payload.name,
          version,
          shortVersion: null,
          publisher: null,
          bundleSize: null,
          dynamicSize: null,
          hasUpdateAvailable: false,
          isManaged: true,
          lastReportedAt: now,
        })
        .onDuplicateKeyUpdate({
          set: {
            name: payload.name,
            version,
            isManaged: true,
            lastReportedAt: now,
          },
        });

      yield* db
        .delete(schema.applicationUninstall)
        .where(
          and(
            eq(schema.applicationUninstall.deviceId, device.id),
            eq(schema.applicationUninstall.applicationId, payload.applicationId),
            eq(schema.applicationUninstall.status, "queued"),
          ),
        );

      yield* writeSystemAudit(
        db,
        {
          organizationId: device.organizationId,
          action: SYSTEM_AUDIT_ACTIONS.mdmCommandResult,
          targetType: "device_command",
          targetId: row.id,
          deviceId: device.id,
          protocol: "win",
          metadata: {
            platform: "win",
            bundleId: payload.bundleId,
            rebootRequired: true,
          },
        },
        {},
      );

      return { status: "ok" as const, duplicate: false, outcome: input.outcome };
    }

    // 1618 means another installation owns the installer mutex. The command
    // stays active and the agent polls again after the deferred retry window,
    // rather than reporting a failure an operator would chase.
    if (input.retryable === true) {
      yield* db
        .update(schema.deviceCommand)
        .set({
          status: "deferred",
          dedupeKey: null,
          resultStatus: "retryable",
          resultDetail:
            detail ??
            "Another installation is in progress (1618); the agent will retry after the deferred window.",
          updatedAt: now,
        })
        .where(eq(schema.deviceCommand.id, row.id));

      yield* writeSystemAudit(
        db,
        {
          organizationId: device.organizationId,
          action: SYSTEM_AUDIT_ACTIONS.commandNotNow,
          targetType: "device_command",
          targetId: row.id,
          deviceId: device.id,
          protocol: "win",
          metadata: {
            platform: "win",
            bundleId: payload.bundleId,
            reason: "Another installation is in progress; the agent will retry.",
          },
        },
        {},
      );

      return { status: "ok" as const, duplicate: false, outcome: input.outcome };
    }

    const succeeded =
      (payload.kind === "install" && input.outcome === "installed") ||
      (payload.kind === "uninstall" && input.outcome === "removed");

    const failureStatus = input.outcome === "unsupported" ? "unsupported" : "failed";

    const resultStatus =
      payload.kind === "install"
        ? input.outcome === "installed"
          ? "installed"
          : failureStatus
        : input.outcome === "removed"
          ? "removed"
          : failureStatus;

    const resultDetail = [
      succeeded ? null : "The command did not satisfy its detection rules.",
      detail,
      detection,
      input.rebootRequired ? "A reboot is required to finish the install." : null,
    ]
      .filter((part): part is string => Boolean(part))
      .join(" · ");

    yield* db
      .update(schema.deviceCommand)
      .set({
        status: succeeded ? "succeeded" : "failed",
        dedupeKey: null,
        resultStatus,
        resultDetail: boundedDetail(resultDetail),
        updatedAt: now,
      })
      .where(eq(schema.deviceCommand.id, row.id));

    if (succeeded && payload.kind === "install") {
      yield* recordApplicationInstall(db, {
        organizationId: device.organizationId,
        deviceId: device.id,
        applicationId: payload.applicationId,
        installerId: payload.installerId ?? null,
        platform: "win",
        bundleId: payload.bundleId,
        at: now,
      });

      // The Win32 inventory cannot see every installer, so the detection
      // result is the freshest version evidence available for this app.
      const version = input.version?.trim() || payload.version;

      yield* db
        .insert(schema.deviceApplication)
        .values({
          deviceId: device.id,
          organizationId: device.organizationId,
          bundleId: payload.bundleId,
          name: payload.name,
          version,
          shortVersion: null,
          publisher: null,
          bundleSize: null,
          dynamicSize: null,
          hasUpdateAvailable: false,
          isManaged: true,
          lastReportedAt: now,
        })
        .onDuplicateKeyUpdate({
          set: {
            name: payload.name,
            version,
            isManaged: true,
            lastReportedAt: now,
          },
        });

      // A queued removal is obsolete the moment a reinstall proves the app is
      // present again.
      yield* db
        .delete(schema.applicationUninstall)
        .where(
          and(
            eq(schema.applicationUninstall.deviceId, device.id),
            eq(schema.applicationUninstall.applicationId, payload.applicationId),
            eq(schema.applicationUninstall.status, "queued"),
          ),
        );
    }

    // A failed install may be a failed upgrade: if the device still has an
    // installed copy of this bundle, its provenance is the older version and
    // must survive so a later uninstall can remove the real app.
    if (!succeeded && payload.kind === "install") {
      const [installed] = yield* db
        .select({ bundleId: schema.deviceApplication.bundleId })
        .from(schema.deviceApplication)
        .where(
          and(
            eq(schema.deviceApplication.deviceId, device.id),
            eq(schema.deviceApplication.bundleId, payload.bundleId),
          ),
        )
        .limit(1);

      if (!installed)
        yield* db
          .delete(schema.applicationInstall)
          .where(
            and(
              eq(schema.applicationInstall.deviceId, device.id),
              eq(schema.applicationInstall.applicationId, payload.applicationId),
            ),
          );
    }

    if (succeeded && payload.kind === "uninstall") {
      yield* db
        .delete(schema.applicationInstall)
        .where(
          and(
            eq(schema.applicationInstall.deviceId, device.id),
            eq(schema.applicationInstall.applicationId, payload.applicationId),
          ),
        );

      yield* db
        .delete(schema.deviceApplication)
        .where(
          and(
            eq(schema.deviceApplication.deviceId, device.id),
            eq(schema.deviceApplication.bundleId, payload.bundleId),
          ),
        );
    }

    const [uninstall] = yield* db
      .select({
        applicationId: schema.applicationUninstall.applicationId,
        status: schema.applicationUninstall.status,
      })
      .from(schema.applicationUninstall)
      .where(
        and(
          eq(schema.applicationUninstall.commandId, row.id),
          eq(schema.applicationUninstall.deviceId, device.id),
        ),
      )
      .limit(1);

    if (uninstall && uninstall.status === "queued")
      yield* db
        .update(schema.applicationUninstall)
        .set({
          status: succeeded ? "succeeded" : "failed",
          resultDetail:
            boundedDetail(resultDetail) ??
            (succeeded
              ? "The agent confirmed the uninstall command and its detection rules."
              : "The agent reported the uninstall did not complete."),
          updatedAt: now,
        })
        .where(
          and(
            eq(schema.applicationUninstall.commandId, row.id),
            eq(schema.applicationUninstall.deviceId, device.id),
            eq(schema.applicationUninstall.status, "queued"),
          ),
        );

    yield* writeSystemAudit(
      db,
      {
        organizationId: device.organizationId,
        action: succeeded
          ? SYSTEM_AUDIT_ACTIONS.mdmCommandResult
          : SYSTEM_AUDIT_ACTIONS.commandFailed,
        targetType: "device_command",
        targetId: row.id,
        deviceId: device.id,
        protocol: "win",
        metadata: {
          platform: "win",
          bundleId: payload.bundleId,
          ...(input.version?.trim() ? { version: input.version.trim() } : {}),
          ...(input.rebootRequired ? { rebootRequired: true } : {}),
          ...(succeeded ? {} : { reason: boundedDetail(detail) ?? input.outcome }),
        },
      },
      {},
    );

    return {
      status: "ok" as const,
      duplicate: false,
      outcome: succeeded ? (payload.kind === "install" ? "installed" : "removed") : input.outcome,
    };
  });
