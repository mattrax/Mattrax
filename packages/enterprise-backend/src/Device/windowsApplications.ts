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
  if (kind === "win32")
    return "Win32 (.exe/.intunewin) packages need the mattraxd management extension (the Intune Management Extension equivalent) or Microsoft Intune. Windows MDM has no CSP that runs an installer, so no command was queued.";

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
