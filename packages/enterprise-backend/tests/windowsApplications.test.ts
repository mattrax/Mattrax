import { describe, expect, it } from "vitest";
import {
  buildMsiInstallJob,
  buildMsixHostedInstallXml,
  isMsiInstaller,
  isMsiProductCode,
  isWindowsPackageFamilyName,
  MSI_INSTALL_LOCURI_PREFIX,
  normalizeMsiProductCode,
  windowsMsiInstallPayload,
  windowsMsiUninstallPayload,
  windowsMsixInstallPayloads,
  windowsMsixUninstallPayload,
  windowsPackageKindFor,
  windowsPackageKindUnsupportedReason,
  windowsStoreInstallPayload,
  windowsStoreUninstallPayload,
} from "../src/Device/windowsApplications.ts";

const productId = "1803A630-3C38-4D2B-9B9A-0CB37243539C";

describe("Windows MSI application delivery", () => {
  it("recognises an MSI ProductCode and normalises it", () => {
    expect(isMsiProductCode(productId)).toBe(true);
    expect(isMsiProductCode(`{${productId}}`)).toBe(true);
    expect(isMsiProductCode("Google.Chrome")).toBe(false);
    expect(normalizeMsiProductCode(productId)).toBe(`{${productId}}`);
    expect(normalizeMsiProductCode(`{${productId.toLowerCase()}}`)).toBe(`{${productId}}`);
  });

  it("recognises MSI installers without trusting only the URL", () => {
    expect(isMsiInstaller({ fileName: "Chrome.msi" })).toBe(true);
    expect(isMsiInstaller({ installerUrl: "https://cdn.example.test/app.msi?sig=1" })).toBe(true);
    expect(isMsiInstaller({ fileName: "setup.exe" })).toBe(false);
    expect(
      isMsiInstaller({
        fileName: "setup.exe",
        installerUrl: "https://cdn.example.test/app.msi",
      }),
    ).toBe(false);
    expect(isMsiInstaller({ installerUrl: "https://cdn.example.test/app.exe" })).toBe(false);
  });

  it("builds the EnterpriseDesktopAppManagement install job", () => {
    const payload = windowsMsiInstallPayload({
      appId: "app-1",
      productId,
      version: "1.2.3",
      url: "https://cdn.example.test/app.msi",
      sha256: "ab".repeat(32),
    });

    expect(payload.kind).toBe("Exec");
    expect(payload.format).toBe("xml");
    expect(payload.locURI).toBe(
      `${MSI_INSTALL_LOCURI_PREFIX}/${encodeURIComponent(`{${productId}}`)}/DownloadInstall`,
    );
    expect(payload.data).toContain(`<MsiInstallJob id="app-1">`);
    expect(payload.data).toContain(`<Product Version="1.2.3">`);
    expect(payload.data).toContain("<ContentURL>https://cdn.example.test/app.msi</ContentURL>");
    expect(payload.data).toContain(`<FileHash>${"AB".repeat(32)}</FileHash>`);
    expect(payload.data).toContain("<CommandLine>/quiet /norestart</CommandLine>");
  });

  it("builds the EnterpriseDesktopAppManagement uninstall command", () => {
    const payload = windowsMsiUninstallPayload({ productId });

    expect(payload).toEqual({
      kind: "Exec",
      locURI: `${MSI_INSTALL_LOCURI_PREFIX}/${encodeURIComponent(`{${productId}}`)}/Uninstall`,
      data: "/quiet /norestart",
      format: "chr",
    });
  });

  it("infers the Windows package kind from an explicit kind, source or file", () => {
    expect(windowsPackageKindFor({ windowsKind: "win32", fileName: "app.msi" })).toBe("win32");
    expect(windowsPackageKindFor({ source: "store", fileName: "app.msi" })).toBe("store");
    expect(windowsPackageKindFor({ fileName: "App.MSIX" })).toBe("msix");
    expect(windowsPackageKindFor({ fileName: "App.appxbundle" })).toBe("appx");
    expect(windowsPackageKindFor({ fileName: "setup.intunewin" })).toBe("win32");
    expect(windowsPackageKindFor({ installerUrl: "https://cdn.example.test/app.msi" })).toBe("msi");
    expect(windowsPackageKindFor({ bundleId: productId })).toBe("msi");
    expect(windowsPackageKindFor({})).toBeUndefined();
  });

  it("validates package family names", () => {
    expect(isWindowsPackageFamilyName("Microsoft.WindowsCalculator_8wekyb3d8bbwe")).toBe(true);
    expect(isWindowsPackageFamilyName("Contoso.App_8wekyb3d8bbwe")).toBe(true);
    expect(isWindowsPackageFamilyName("Microsoft.WindowsCalculator")).toBe(false);
    expect(isWindowsPackageFamilyName("9WZDNCRFJ3PZ")).toBe(false);
  });

  it("builds the MSIX HostedInstall job with framework dependencies", () => {
    const xml = buildMsixHostedInstallXml({
      packageUri: "https://cdn.example.test/App.msix?token=a&b=1",
      dependencies: ["https://cdn.example.test/Framework.msix"],
      userContext: true,
    });

    expect(xml).toContain(
      '<Application PackageUri="https://cdn.example.test/App.msix?token=a&amp;b=1" DeploymentOptions="0">',
    );
    expect(xml).toContain('<Dependency PackageUri="https://cdn.example.test/Framework.msix" />');
    expect(xml).toContain("</Dependencies>");
  });

  it("queues the Add node before HostedInstall for an MSIX package", () => {
    const payloads = windowsMsixInstallPayloads({
      packageFamilyName: "Contoso.App_8wekyb3d8bbwe",
      packageUri: "https://cdn.example.test/App.msix",
      dependencies: ["https://cdn.example.test/Framework.msix"],
    });

    expect(payloads.map((payload) => payload.kind)).toEqual(["Add", "Exec"]);
    expect(payloads[0]!.locURI).toBe(
      "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/Contoso.App_8wekyb3d8bbwe",
    );
    expect(payloads[1]!.locURI).toMatch(/\/HostedInstall$/);
    expect(payloads[1]!.format).toBe("xml");
    expect(payloads[1]!.data).toContain("<Application PackageUri=");
  });

  it("uses the user scope for MSIX and Store payloads", () => {
    const msix = windowsMsixInstallPayloads({
      packageFamilyName: "Contoso.App_8wekyb3d8bbwe",
      packageUri: "https://cdn.example.test/App.msix",
      context: "user",
    });
    const store = windowsStoreInstallPayload({
      packageFamilyName: "Microsoft.WindowsCalculator_8wekyb3d8bbwe",
      context: "user",
    });

    expect(msix.every((payload) => payload.locURI.startsWith("./User/"))).toBe(true);
    expect(store.locURI).toBe(
      "./User/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/Microsoft.WindowsCalculator_8wekyb3d8bbwe/StoreInstall",
    );
  });

  it("builds StoreInstall and packaged-app uninstall commands", () => {
    const install = windowsStoreInstallPayload({
      packageFamilyName: "Microsoft.WindowsCalculator_8wekyb3d8bbwe",
    });
    expect(install).toMatchObject({ kind: "Exec", data: "", format: "xml" });

    expect(
      windowsStoreUninstallPayload({
        packageFamilyName: "Microsoft.WindowsCalculator_8wekyb3d8bbwe",
      }).locURI,
    ).toBe(
      "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppManagement/AppStore/Microsoft.WindowsCalculator_8wekyb3d8bbwe",
    );

    expect(
      windowsMsixUninstallPayload({
        packageFamilyName: "Contoso.App_8wekyb3d8bbwe",
        kind: "msix",
        context: "user",
      }),
    ).toMatchObject({
      kind: "Delete",
      locURI:
        "./User/Vendor/MSFT/EnterpriseModernAppManagement/AppManagement/nonStore/Contoso.App_8wekyb3d8bbwe",
    });
  });

  it("reports Win32 rather than queueing an install Windows cannot run", () => {
    const reason = windowsPackageKindUnsupportedReason("win32");

    expect(reason).toContain("mattraxd");
    expect(reason).toContain("no CSP");
    expect(windowsPackageKindUnsupportedReason("msix")).toBeUndefined();
    expect(windowsPackageKindUnsupportedReason(undefined)).toContain("recognised package type");
  });

  it("escapes values placed in the job XML", () => {
    const job = buildMsiInstallJob({
      appId: "app<1>",
      version: "1.0",
      url: "https://cdn.example.test/app.msi?a=1&b=2",
    });

    expect(job).toContain("app&lt;1&gt;");
    expect(job).toContain("a=1&amp;b=2");
    expect(job).not.toContain("<FileHash>");
  });
});
