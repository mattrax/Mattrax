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
  recordWindowsAgentApplicationResult,
  windowsAgentApplicationCommands,
  windowsWin32CommandPayload,
  windowsWin32PayloadProblem,
} from "../src/Device/windowsApplications.ts";
import { makeDb, runEffect } from "./helpers.js";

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

  it("treats Win32 as a supported package kind", () => {
    expect(windowsPackageKindUnsupportedReason("win32")).toBeUndefined();
    expect(windowsPackageKindUnsupportedReason("msix")).toBeUndefined();
    expect(windowsPackageKindUnsupportedReason(undefined)).toContain("recognised package type");
  });

  it("builds a SYSTEM Win32 command with defaults and detection rules", () => {
    const payload = windowsWin32CommandPayload({
      kind: "install",
      applicationId: "app-1",
      installerId: "installer-1",
      name: "Vendor Tool",
      bundleId: "Vendor.Tool",
      version: "3.2",
      url: "https://cdn.example.test/tool.exe",
      sha256: "AB".repeat(32),
      fileName: "tool.exe",
      command: "tool.exe /S",
      detectionRules: [
        { type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe`, version: "3.0" },
        { type: "msi", productCode: productId },
      ],
    });

    expect(payload).toMatchObject({
      kind: "install",
      applicationId: "app-1",
      installerId: "installer-1",
      context: "system",
      successExitCodes: [0],
      rebootExitCodes: [3010],
      sha256: "ab".repeat(32),
      timeoutSeconds: 3600,
    });
    expect(payload.detectionRules).toEqual([
      { type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe`, version: "3.0" },
      { type: "msi", productCode: productId },
    ]);
  });

  it("refuses a Win32 install without HTTPS and a SHA-256", () => {
    expect(
      windowsWin32PayloadProblem({
        kind: "install",
        url: "http://cdn.example.test/tool.exe",
        sha256: "ab".repeat(32),
        command: "setup.exe /silent",
      }),
    ).toContain("HTTPS");

    expect(
      windowsWin32PayloadProblem({
        kind: "install",
        url: "https://cdn.example.test/tool.exe",
        sha256: null,
        command: "setup.exe /silent",
      }),
    ).toContain("SHA-256");

    expect(
      windowsWin32PayloadProblem({
        kind: "uninstall",
        command: "setup.exe /uninstall /silent",
      }),
    ).toBeUndefined();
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

describe("Windows Win32 agent delivery", () => {
  const now = new Date("2026-12-01T10:00:00.000Z");
  const organizationId = "org-1";
  const deviceId = "win-1";

  const installPayload = () =>
    windowsWin32CommandPayload({
      kind: "install",
      applicationId: "app-1",
      installerId: "installer-1",
      name: "Vendor Tool",
      bundleId: "Vendor.Tool",
      version: "3.2",
      url: "https://cdn.example.test/tool.exe",
      sha256: "ab".repeat(32),
      fileName: "tool.exe",
      command: "tool.exe /S",
      detectionRules: [{ type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` }],
    });

  const commandRow = (
    overrides: {
      id?: string;
      requestType?: string;
      payload?: ReturnType<typeof installPayload>;
      status?: string;
      resultStatus?: string | null;
    } = {},
  ) => ({
    id: "win32-command-1",
    organizationId,
    deviceId,
    requestType: "WindowsWin32Install",
    payload: installPayload(),
    userId: null,
    status: "queued",
    dedupeKey: "dedupe-1",
    expiresAt: null,
    resultStatus: null,
    resultDetail: null,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  });

  it("hands out queued commands and marks them sent", async () => {
    const db = makeDb({ device_command: [commandRow()] });

    const result = await runEffect(
      windowsAgentApplicationCommands(db, organizationId, deviceId, now),
    );

    expect(result.commands).toHaveLength(1);
    expect(result.commands[0]).toMatchObject({
      commandId: "win32-command-1",
      applicationId: "app-1",
      kind: "install",
      context: "system",
      successExitCodes: [0],
      rebootExitCodes: [3010],
    });
    expect(db.store.device_command![0]).toMatchObject({ status: "sent" });
  });

  it("records an installed result, version and provenance", async () => {
    const db = makeDb({ device_command: [commandRow({ status: "sent" })] });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-command-1",
          applicationId: "app-1",
          kind: "install",
          outcome: "installed",
          exitCode: 0,
          version: "3.2.1",
          rebootRequired: false,
          detection: [{ rule: String.raw`file:C:\Program Files\Vendor\tool.exe`, detected: true }],
          stdout: "done",
          stderr: "",
          detail: null,
          durationMs: 1200,
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", duplicate: false, outcome: "installed" });
    expect(db.store.device_command![0]).toMatchObject({
      status: "succeeded",
      resultStatus: "installed",
      dedupeKey: null,
    });
    expect(db.store.application_install![0]).toMatchObject({
      deviceId,
      applicationId: "app-1",
      installerId: "installer-1",
      platform: "win",
      bundleId: "Vendor.Tool",
    });
    expect(db.store.device_application![0]).toMatchObject({
      deviceId,
      bundleId: "Vendor.Tool",
      version: "3.2.1",
      isManaged: true,
    });
    expect(db.store.audit_log!.filter((row) => row.action === "mdm.command_result")).toHaveLength(
      1,
    );
  });

  it("is idempotent: a replayed result does not double-write", async () => {
    const db = makeDb({ device_command: [commandRow({ status: "sent" })] });
    const payload = {
      commandId: "win32-command-1",
      applicationId: "app-1",
      kind: "install" as const,
      outcome: "installed" as const,
      exitCode: 0,
      version: "3.2.1",
      rebootRequired: false,
      detection: [],
    };

    await runEffect(
      recordWindowsAgentApplicationResult(db, { id: deviceId, organizationId }, payload, now),
    );
    const second = await runEffect(
      recordWindowsAgentApplicationResult(db, { id: deviceId, organizationId }, payload, now),
    );

    expect(second).toMatchObject({ status: "ok", duplicate: true, outcome: "installed" });
    expect(db.store.application_install).toHaveLength(1);
    expect(db.store.audit_log!.filter((row) => row.action === "mdm.command_result")).toHaveLength(
      1,
    );
  });

  it("defers 1618 so the agent retries another install in progress", async () => {
    const db = makeDb({ device_command: [commandRow({ status: "sent" })] });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-command-1",
          applicationId: "app-1",
          kind: "install",
          outcome: "failed",
          exitCode: 1618,
          retryable: true,
          detection: [],
          detail: "Another installation is in progress (1618).",
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", duplicate: false, outcome: "failed" });
    expect(db.store.device_command![0]).toMatchObject({
      status: "deferred",
      resultStatus: "retryable",
    });
    expect(db.store.application_install ?? []).toHaveLength(0);
    expect(
      db.store.audit_log!.filter((row) => row.action === "device.command_not_now"),
    ).toHaveLength(1);
  });

  it("accepts a pending-reboot result without re-running the installer", async () => {
    const db = makeDb({ device_command: [commandRow({ status: "sent" })] });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-command-1",
          applicationId: "app-1",
          kind: "install",
          outcome: "pending-reboot",
          exitCode: 3010,
          rebootRequired: true,
          detection: [],
          detail: "The installer requested a reboot.",
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", outcome: "pending-reboot" });
    expect(db.store.device_command![0]).toMatchObject({
      status: "succeeded",
      resultStatus: "pending_reboot",
    });
    expect(db.store.application_install).toHaveLength(1);

    // The command must not be handed back to the agent: a deferred row would
    // re-run the installer every retry window until the reboot.
    const sync = await runEffect(
      windowsAgentApplicationCommands(db, organizationId, deviceId, now),
    );
    expect(sync.commands).toHaveLength(0);

    expect(db.store.audit_log!.filter((row) => row.action === "mdm.command_result")).toHaveLength(
      1,
    );
  });

  it("keeps an older install's provenance when an upgrade fails", async () => {
    const db = makeDb({
      device_command: [
        commandRow({ status: "sent", payload: { ...installPayload(), version: "4.0" } }),
      ],
      application_install: [
        {
          id: "install-v1",
          organizationId,
          deviceId,
          applicationId: "app-1",
          installerId: "installer-1",
          platform: "win",
          bundleId: "Vendor.Tool",
          createdAt: now,
          updatedAt: now,
        },
      ],
      device_application: [
        {
          deviceId,
          organizationId,
          bundleId: "Vendor.Tool",
          name: "Vendor Tool",
          version: "3.2",
          isManaged: true,
          hasUpdateAvailable: false,
          lastReportedAt: now,
        },
      ],
    });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-command-1",
          applicationId: "app-1",
          kind: "install",
          outcome: "failed",
          exitCode: 1,
          detection: [{ rule: String.raw`file:C:\Program Files\Vendor\tool.exe`, detected: false }],
          detail: "The v2 installer exited 1.",
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", outcome: "failed" });
    // v1 is still installed, so the failed v2 attempt must not erase the
    // provenance that lets an uninstall remove the real app.
    expect(db.store.application_install).toHaveLength(1);
    expect(db.store.device_application![0]).toMatchObject({ version: "3.2" });
  });

  it("records an unsupported install result without claiming provenance", async () => {
    const db = makeDb({ device_command: [commandRow({ status: "sent" })] });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-command-1",
          applicationId: "app-1",
          kind: "install",
          outcome: "unsupported",
          detection: [
            {
              rule: String.raw`registry:HKLM\Software\Vendor\Version`,
              detected: false,
              detail: "The environment variable %Missing% is not set.",
            },
          ],
          detail: "The detection rules cannot be evaluated.",
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", outcome: "unsupported" });
    expect(db.store.device_command![0]).toMatchObject({
      status: "failed",
      resultStatus: "unsupported",
    });
    expect(db.store.application_install ?? []).toHaveLength(0);
  });

  it("never deletes provenance for an unsupported uninstall result", async () => {
    const payload = windowsWin32CommandPayload({
      kind: "uninstall",
      applicationId: "app-1",
      installerId: "installer-1",
      name: "Vendor Tool",
      bundleId: "Vendor.Tool",
      command: "tool.exe /uninstall",
      detectionRules: [{ type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` }],
    });

    const db = makeDb({
      device_command: [
        commandRow({
          id: "win32-uninstall-1",
          requestType: "WindowsWin32Uninstall",
          payload,
          status: "sent",
        }),
      ],
      application_install: [
        {
          id: "install-1",
          organizationId,
          deviceId,
          applicationId: "app-1",
          installerId: "installer-1",
          platform: "win",
          bundleId: "Vendor.Tool",
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-uninstall-1",
          applicationId: "app-1",
          kind: "uninstall",
          outcome: "unsupported",
          detection: [{ rule: String.raw`file:C:\missing`, detected: false, detail: "unknown" }],
          detail: "The detection rules cannot be evaluated.",
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", outcome: "unsupported" });
    expect(db.store.device_command![0]).toMatchObject({
      status: "failed",
      resultStatus: "unsupported",
    });
    expect(db.store.application_install).toHaveLength(1);
  });

  it("records a failed detection as a failure with diagnostics", async () => {
    const db = makeDb({ device_command: [commandRow({ status: "sent" })] });

    await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-command-1",
          applicationId: "app-1",
          kind: "install",
          outcome: "not-detected",
          exitCode: 0,
          detection: [{ rule: String.raw`file:C:\Program Files\Vendor\tool.exe`, detected: false }],
          detail: "The detection rules still report the app as absent.",
        },
        now,
      ),
    );

    expect(db.store.device_command![0]).toMatchObject({
      status: "failed",
      resultStatus: "failed",
    });
    expect(db.store.device_command![0]!.resultDetail).toContain("detection rules");
    expect(db.store.application_install ?? []).toHaveLength(0);
    expect(db.store.audit_log!.some((row) => row.action === "device.command_failed")).toBe(true);
  });

  it("removes provenance when the agent confirms an uninstall", async () => {
    const payload = windowsWin32CommandPayload({
      kind: "uninstall",
      applicationId: "app-1",
      installerId: "installer-1",
      name: "Vendor Tool",
      bundleId: "Vendor.Tool",
      command: "tool.exe /uninstall",
      detectionRules: [{ type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` }],
    });

    const db = makeDb({
      device_command: [
        commandRow({
          id: "win32-uninstall-1",
          requestType: "WindowsWin32Uninstall",
          payload,
          status: "sent",
        }),
      ],
      application_install: [
        {
          id: "install-1",
          organizationId,
          deviceId,
          applicationId: "app-1",
          installerId: "installer-1",
          platform: "win",
          bundleId: "Vendor.Tool",
          createdAt: now,
          updatedAt: now,
        },
      ],
      device_application: [
        {
          deviceId,
          organizationId,
          bundleId: "Vendor.Tool",
          name: "Vendor Tool",
          version: "3.2",
          isManaged: true,
          hasUpdateAvailable: false,
          lastReportedAt: now,
        },
      ],
      application_uninstall: [
        {
          id: "uninstall-1",
          organizationId,
          deviceId,
          applicationId: "app-1",
          installerId: "installer-1",
          platform: "win",
          bundleId: "Vendor.Tool",
          commandId: "win32-uninstall-1",
          status: "queued",
          verification: "command",
          requestedAt: now,
          deadline: new Date(now.getTime() + 86_400_000),
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    const result = await runEffect(
      recordWindowsAgentApplicationResult(
        db,
        { id: deviceId, organizationId },
        {
          commandId: "win32-uninstall-1",
          applicationId: "app-1",
          kind: "uninstall",
          outcome: "removed",
          exitCode: 0,
          detection: [{ rule: String.raw`file:C:\Program Files\Vendor\tool.exe`, detected: false }],
        },
        now,
      ),
    );

    expect(result).toMatchObject({ status: "ok", outcome: "removed" });
    expect(db.store.application_install).toHaveLength(0);
    expect(db.store.device_application).toHaveLength(0);
    expect(db.store.application_uninstall![0]).toMatchObject({ status: "succeeded" });
  });
});
