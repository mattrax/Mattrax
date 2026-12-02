import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  EnterpriseBadRequest,
  EnterpriseNotFound,
  EnterprisePermissionDenied,
} from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  request,
  runEffect,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
} from "./helpers.js";

const organizationId = "org-1";
const otherOrganizationId = "org-2";

const makeContext = (role: "owner" | "member" = "owner") => {
  const db = makeDb();
  const now = new Date();

  const user = {
    id: role === "owner" ? "user-1" : "user-2",
    name: role === "owner" ? "Owner" : "Member",
    email: role + "@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
  };

  db.store.account.push(user);

  for (const id of [organizationId, otherOrganizationId]) {
    db.store.organization.push({
      id,
      name: id === organizationId ? "Acme" : "Other",
      slug: id,
      createdAt: now,
      updatedAt: now,
    });
  }

  db.store.member.push(
    {
      id: "member-1",
      organizationId,
      accountId: user.id,
      role,
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "member-2",
      organizationId: otherOrganizationId,
      accountId: user.id,
      role: "owner",
      createdAt: now,
      updatedAt: now,
    },
  );

  db.store.device.push(
    {
      id: "device-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "Mac 1",
      serial: "SERIAL-1",
      osEdition: "macOS",
      osVersion: "14.0",
      enrolledAt: now,
      lastSeenAt: now,
    },
    {
      id: "iphone-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "iPhone 1",
      serial: "IPHONE-1",
      osEdition: "iOS",
      osVersion: "17.0",
      enrolledAt: now,
      lastSeenAt: now,
    },
    {
      id: "windows-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      osEdition: "Windows",
      osVersion: "11.0",
      enrolledAt: now,
      lastSeenAt: now,
    },
  );

  db.store.apple_push_certificate.push({
    organizationId,
    email: user.email,
    topic: "com.apple.mgmt.External.acme",
    certPem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
    updatedAt: now,
  });

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie
        ? Effect.succeed({ user, apiToken: undefined })
        : Effect.fail(new (class extends Error {})("Unauthenticated"));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      // SAFETY: the in-memory fake implements the query/insert/update surface the
      // service uses at runtime, but not the full `Db` service type.
      db,
      schema,
      origin: "https://enterprise.test",
      // SAFETY: this test never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods this test exercises.
      auth: auth as any,
      authSecret: "software-catalogue-test-secret",
      appleApi: {
        fetch: (async () => new Response("{}")) as typeof globalThis.fetch,
      },
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

const addChrome = (
  service: ReturnType<typeof makeContext>["service"],
  headers: Record<string, string>,
) =>
  runEffect(
    service.addSoftwareCatalogueTitle(request(headers), organizationId, "google-chrome", {
      methods: [{ methodId: "ios-app-store" }, { methodId: "android-play" }],
    }),
  );

describe("software catalogue API", () => {
  it("searches by name, alias and vendor", async () => {
    const { service, headers } = makeContext();

    const byName = await runEffect(
      service.searchSoftwareCatalogue(request(headers), organizationId, { q: "chrome" }),
    );
    expect(byName.items[0]?.id).toBe("google-chrome");
    expect(byName.total).toBeGreaterThan(0);
    expect(byName.facets.categories.length).toBeGreaterThan(0);

    const byAlias = await runEffect(
      service.searchSoftwareCatalogue(request(headers), organizationId, { q: "vscode" }),
    );
    expect(byAlias.items[0]?.id).toBe("visual-studio-code");

    const byVendor = await runEffect(
      service.searchSoftwareCatalogue(request(headers), organizationId, { q: "microsoft" }),
    );
    expect(byVendor.items.map((title: { id: string }) => title.id)).toContain("microsoft-teams");
  });

  it("filters by platform and paginates", async () => {
    const { service, headers } = makeContext();

    const android = await runEffect(
      service.searchSoftwareCatalogue(request(headers), organizationId, {
        platform: "android",
        limit: 2,
        offset: 0,
      }),
    );

    expect(android.items).toHaveLength(2);
    expect(android.total).toBeGreaterThan(2);
    for (const title of android.items) expect(title.platforms).toContain("android");
  });

  it("returns one title and its existing additions", async () => {
    const { service, headers } = makeContext();

    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "google-chrome"),
    );

    expect(detail.title.name).toBe("Google Chrome");
    expect(detail.additions).toEqual([]);

    await addChrome(service, headers);

    const after = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "google-chrome"),
    );
    expect(after.additions).toHaveLength(2);
    expect(after.additions.map((row: { methodId: string }) => row.methodId).sort()).toEqual([
      "android-play",
      "ios-app-store",
    ]);
  });

  it("adds the right application and installer for each method", async () => {
    const { db, service, headers } = makeContext();

    const result = await addChrome(service, headers);

    expect(result.applications).toHaveLength(2);
    expect(
      result.applications.every((application: { created: boolean }) => application.created),
    ).toBe(true);

    expect(db.store.application).toHaveLength(2);
    expect(db.store.application).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          name: "Google Chrome (iOS)",
          platform: "apple",
          source: "store",
          bundleId: "com.google.chrome.ios",
          storeId: "535886823",
          catalogueTitleId: "google-chrome",
          catalogueMethodId: "ios-app-store",
          catalogueTarget: "ios",
          catalogueKind: "apple-app-store",
        }),
        expect.objectContaining({
          name: "Google Chrome (Android)",
          platform: "android",
          source: "store",
          bundleId: "com.android.chrome",
          catalogueTitleId: "google-chrome",
          catalogueMethodId: "android-play",
          catalogueTarget: "android",
          catalogueKind: "android-play",
        }),
      ]),
    );

    expect(db.store.application_installer).toHaveLength(2);
    expect(db.store.audit_log.map((row: any) => row.action)).toContain(
      "application.catalogue_added",
    );
  });

  it("is idempotent for a method the tenant already added", async () => {
    const { db, service, headers } = makeContext();

    const first = await addChrome(service, headers);
    const second = await addChrome(service, headers);

    expect(second.applications).toHaveLength(2);
    expect(
      second.applications.every((application: { created: boolean }) => !application.created),
    ).toBe(true);
    expect(second.applications.map((application: { id: string }) => application.id)).toEqual(
      first.applications.map((application: { id: string }) => application.id),
    );
    expect(db.store.application).toHaveLength(2);
  });

  it("treats a concurrent retry as one add", async () => {
    const { db, service, headers } = makeContext();

    const [first, second] = await Promise.all([
      addChrome(service, headers),
      addChrome(service, headers),
    ]);

    expect(first.applications).toHaveLength(2);
    expect(second.applications).toHaveLength(2);
    expect(db.store.application).toHaveLength(2);
    expect(
      db.store.application_installer.filter((row: any) => row.source === "store"),
    ).toHaveLength(2);
  });

  it("re-reads the winner when the unique index rejects a competing insert", async () => {
    const { db, service, headers } = makeContext();
    const now = new Date();
    const originalInsert = db.insert.bind(db);
    let replaced = false;

    // Keep the winner row after the rejected transaction, exactly as a
    // separate committed transaction would. The default fake transaction
    // restores its snapshot on failure, which would also remove the winner.
    db.transaction = ((work: any) => Effect.suspend(() => work(db))) as any;

    // The in-memory fake does not enforce unique indexes, so inject the exact
    // failure MySQL produces after another writer commits the same title/method.
    db.insert = ((table: any) => {
      if (!replaced && table === schema.application) {
        replaced = true;
        db.store.application.push({
          id: "winner-app",
          organizationId,
          name: "Google Chrome (Android)",
          platform: "android",
          source: "store",
          bundleId: "com.android.chrome",
          version: null,
          catalogueTitleId: "google-chrome",
          catalogueMethodId: "android-play",
          catalogueTarget: "android",
          catalogueKind: "android-play",
          notes: null,
          removeOnUnassign: false,
          createdAt: now,
          updatedAt: now,
        });

        return {
          values: () =>
            Effect.fail(
              new Error(
                "Duplicate entry 'google-chrome-org-1-android-play' for key 'application_catalogue_method_unique'",
              ),
            ),
        } as any;
      }

      return originalInsert(table);
    }) as any;

    const result = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "google-chrome", {
        methods: [{ methodId: "android-play" }],
      }),
    );

    expect(result.applications).toMatchObject([
      { id: "winner-app", methodId: "android-play", created: false },
    ]);
    expect(db.store.application).toHaveLength(1);
  });

  it("queues redirect-based Windows MSI catalogue methods", async () => {
    const { db, service, headers } = makeContext();

    for (const titleId of ["microsoft-edge", "mozilla-firefox"]) {
      const added = await runEffect(
        service.addSoftwareCatalogueTitle(request(headers), organizationId, titleId, {
          methods: [
            {
              methodId: "windows-msi",
              productCode: "8A69F5D9-4B3D-4F7E-9C5A-1B2C3D4E5F60",
            },
          ],
        }),
      );

      const applicationId = added.applications[0]!.id;
      db.store.application_device.push({ deviceId: "windows-1", applicationId });

      const installed = await runEffect(
        service.installApplication(request(headers), organizationId, applicationId),
      );

      expect(installed, titleId).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
      const command = db.store.device_command.at(-1)!;
      expect(command, titleId).toMatchObject({
        requestType: "InstallApplication",
        deviceId: "windows-1",
      });
      expect(command.payload.locURI, titleId).toContain(
        encodeURIComponent("{8A69F5D9-4B3D-4F7E-9C5A-1B2C3D4E5F60}"),
      );
      expect(command.payload.data, titleId).toContain("<ContentURL>https://");
    }
  });

  it("installs a macOS App Store title only on Macs and an iOS title only on iPhones", async () => {
    const { db, service, headers } = makeContext();

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "slack", {
        methods: [{ methodId: "macos-app-store" }, { methodId: "ios-app-store" }],
      }),
    );

    const macApp = added.applications.find(
      (application: { target: string }) => application.target === "macos",
    )!;
    const iosApp = added.applications.find(
      (application: { target: string }) => application.target === "ios",
    )!;

    for (const deviceId of ["device-1", "iphone-1"])
      db.store.application_device.push(
        { deviceId, applicationId: macApp.id },
        { deviceId, applicationId: iosApp.id },
      );

    const macInstall = await runEffect(
      service.installApplication(request(headers), organizationId, macApp.id),
    );
    expect(macInstall).toMatchObject({ status: "ok", queued: 1, skipped: 1 });
    expect(db.store.device_command.at(-1)).toMatchObject({
      deviceId: "device-1",
      requestType: "InstallApplication",
    });

    const iosInstall = await runEffect(
      service.installApplication(request(headers), organizationId, iosApp.id),
    );
    expect(iosInstall).toMatchObject({ status: "ok", queued: 1, skipped: 1 });
    expect(db.store.device_command.at(-1)).toMatchObject({
      deviceId: "iphone-1",
      requestType: "InstallApplication",
    });
  });

  it("queues a large install in batched statements and dedupes a repeat", async () => {
    const { db, service, headers } = makeContext();
    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "microsoft-edge", {
        methods: [{ methodId: "windows-msi", productCode: "8A69F5D9-4B3D-4F7E-9C5A-1B2C3D4E5F60" }],
      }),
    );
    const applicationId = added.applications[0]!.id;
    const template = db.store.device.find((row: any) => row.id === "windows-1");
    const deviceIds = Array.from({ length: 12 }, (_, index) => `bulk-win-${index}`);

    for (const deviceId of deviceIds) {
      db.store.device.push({ ...template, id: deviceId, serial: deviceId.toUpperCase() });
      db.store.application_device.push({ deviceId, applicationId });
    }

    let commandInserts = 0;
    let provenanceInserts = 0;
    const insert = db.insert.bind(db);

    (db as any).insert = (table: any) => {
      if (table === schema.deviceCommand) commandInserts++;
      if (table === schema.applicationInstall) provenanceInserts++;

      return insert(table);
    };

    const first = await runEffect(
      service.installApplication(request(headers), organizationId, applicationId),
    );

    expect(first).toMatchObject({ queued: 12, skipped: 0 });
    expect(commandInserts).toBe(1);
    expect(provenanceInserts).toBe(1);
    expect(db.store.device_command).toHaveLength(12);
    expect(db.store.application_install).toHaveLength(12);

    const second = await runEffect(
      service.installApplication(request(headers), organizationId, applicationId),
    );

    expect(second).toMatchObject({ queued: 12, skipped: 0 });
    // A duplicate install extends the queue instead of inserting again.
    expect(commandInserts).toBe(1);
    expect(db.store.device_command).toHaveLength(12);
  });

  it("rejects a deployment path the pipeline cannot deliver", async () => {
    const { db, service, headers } = makeContext();

    await expect(
      runEffect(
        service.addSoftwareCatalogueTitle(request(headers), organizationId, "windows-terminal", {
          methods: [{ methodId: "windows-store" }],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    expect(db.store.application).toHaveLength(0);
  });

  it("adds a Microsoft Store title when its Package Family Name is supplied", async () => {
    const { db, service, headers } = makeContext();

    const created = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "windows-terminal", {
        methods: [
          {
            methodId: "windows-store",
            packageFamilyName: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
          },
        ],
      }),
    );

    expect(created.applications).toHaveLength(1);
    expect(db.store.application[0]).toMatchObject({
      platform: "win",
      source: "store",
      bundleId: "Microsoft.WindowsTerminal_8wekyb3d8bbwe",
      storeId: "9N0DX20HK701",
    });
    expect(db.store.application_installer[0]).toMatchObject({
      windowsKind: "store",
      installContext: "system",
    });
  });

  it("queues a catalogue MSIX even when its URL has no extension", async () => {
    const { db, service, headers } = makeContext();
    const packageFamilyName = "MSTeams_8wekyb3d8bbwe";

    const created = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "microsoft-teams", {
        methods: [{ methodId: "windows-msix", packageFamilyName }],
      }),
    );

    expect(created.applications).toHaveLength(1);
    expect(db.store.application_installer[0]).toMatchObject({
      windowsKind: "msix",
      installContext: "system",
    });

    const now = new Date();

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      capabilities: ["mattraxd"],
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application_device.push({
      deviceId: "win-1",
      applicationId: created.applications[0]!.id,
    });

    const result = await runEffect(
      service.installApplication(
        request(headers),
        organizationId,
        created.applications[0]!.id,
      ),
    );

    expect(result).toMatchObject({ queued: 1, skipped: 0 });
    expect(
      db.store.device_command.find(
        (row: any) => row.requestType === "WindowsAddApplication",
      )?.payload.locURI,
    ).toContain(packageFamilyName);
    expect(
      db.store.device_command.find((row: any) => row.requestType === "InstallApplication")
        ?.payload.locURI,
    ).toMatch(/\/HostedInstall$/);
  });

  it("requires a ProductCode for a Windows MSI", async () => {
    const { db, service, headers } = makeContext();

    await expect(
      runEffect(
        service.addSoftwareCatalogueTitle(request(headers), organizationId, "google-chrome", {
          methods: [{ methodId: "windows-msi" }],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    const created = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "google-chrome", {
        methods: [
          {
            methodId: "windows-msi",
            productCode: "8a69f5d9-4b3d-4f7e-9c5a-1b2c3d4e5f60",
          },
        ],
      }),
    );

    expect(created.applications).toHaveLength(1);
    expect(db.store.application[0]).toMatchObject({
      platform: "win",
      source: "manifest",
      bundleId: "{8A69F5D9-4B3D-4F7E-9C5A-1B2C3D4E5F60}",
      manifestUrl: "https://dl.google.com/dl/chrome/install/googlechromestandaloneenterprise64.msi",
    });
  });

  it("queues a direct vendor PKG through InstallEnterpriseApplication", async () => {
    const { db, service, headers } = makeContext();

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "microsoft-teams", {
        methods: [{ methodId: "macos-pkg" }],
      }),
    );

    const applicationId = added.applications[0]!.id;
    db.store.application_device.push({ deviceId: "device-1", applicationId });

    const installed = await runEffect(
      service.installApplication(request(headers), organizationId, applicationId),
    );

    expect(installed).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    expect(db.store.device_command[0]).toMatchObject({
      requestType: "InstallEnterpriseApplication",
      deviceId: "device-1",
    });
    // SAFETY: the direct PKG path builds this payload shape.
    const payload = db.store.device_command[0]!.payload as any;
    expect(payload.Manifest.items[0].assets[0]).toEqual({
      kind: "software-package",
      url: "https://go.microsoft.com/fwlink/?linkid=2249065",
    });
    expect(payload.Manifest.items[0].metadata["bundle-identifier"]).toBe("com.microsoft.teams2");
  });

  it("refuses a catalogue vendor PKG served over plain HTTP", async () => {
    const { db, service, headers } = makeContext();

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "microsoft-teams", {
        methods: [{ methodId: "macos-pkg" }],
      }),
    );

    const applicationId = added.applications[0]!.id;
    const app = db.store.application.find((row: any) => row.id === applicationId)!;
    const installer = db.store.application_installer.find(
      (row: any) => row.applicationId === applicationId,
    )!;

    app.manifestUrl = "http://example.test/Teams.pkg";
    installer.manifestUrl = "http://example.test/Teams.pkg";
    db.store.application_device.push({ deviceId: "device-1", applicationId });

    const installed = await runEffect(
      service.installApplication(request(headers), organizationId, applicationId),
    );

    expect(installed).toMatchObject({ status: "ok", queued: 0, skipped: 1 });
    expect(installed.message).toContain("HTTPS");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("lets a reader search but not add", async () => {
    const { service, headers } = makeContext("member");

    const readable = await runEffect(
      service.searchSoftwareCatalogue(request(headers), organizationId, { q: "slack" }),
    );
    expect(readable.items[0]?.id).toBe("slack");

    await expect(addChrome(service, headers)).rejects.toBeInstanceOf(EnterprisePermissionDenied);
  });

  it("does not leak another tenant's title state", async () => {
    const { service, headers } = makeContext();

    await addChrome(service, headers);

    const other = await runEffect(
      service.searchSoftwareCatalogue(request(headers), otherOrganizationId, { q: "chrome" }),
    );
    expect(other.additions).toEqual([]);
  });


  it("returns the versioned release feed on a title", async () => {
    const { service, headers } = makeContext();

    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace"),
    );

    expect(detail.releaseFeed).toMatchObject({
      origin: "bundled",
      status: "never",
      stale: false,
    });
    expect(detail.releases.length).toBeGreaterThan(0);
    expect(detail.releases[0]).toMatchObject({
      titleId: "zoom-workplace",
      methodId: "macos-pkg",
      artifact: "pkg",
      installable: true,
    });
  });

  it("converts the latest feed release into a hash-pinned installer", async () => {
    const { db, service, headers } = makeContext();

    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace"),
    );
    const release = detail.releases.find((row: any) => row.installable)!;

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
        methods: [{ methodId: "macos-pkg", channel: "latest" }],
      }),
    );

    const applicationId = added.applications[0]!.id;

    expect(added.applications[0]).toMatchObject({
      created: true,
      releaseId: release.id,
      version: release.version,
    });
    expect(db.store.application[0]).toMatchObject({
      catalogueTitleId: "zoom-workplace",
      catalogueMethodId: "macos-pkg",
      catalogueKind: "apple-pkg",
      manifestUrl: release.downloadUrl,
      version: release.version,
    });
    expect(db.store.application_installer[0]).toMatchObject({
      manifestUrl: release.downloadUrl,
      version: release.version,
      sha256: release.sha256,
      minOsVersion: release.minOsVersion,
    });

    db.store.application_device.push({ deviceId: "device-1", applicationId });

    const installed = await runEffect(
      service.installApplication(request(headers), organizationId, applicationId),
    );

    expect(installed).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    // SAFETY: the feed path builds an inline InstallEnterpriseApplication manifest.
    const payload = db.store.device_command.at(-1)!.payload as any;
    expect(payload.Manifest.items[0].assets[0]).toMatchObject({
      url: release.downloadUrl,
      sha256: release.sha256,
    });
    expect(payload.Manifest.items[0].metadata["bundle-identifier"]).toBe("us.zoom.xos");
  });

  it("pins an older feed version when asked", async () => {
    const { db, service, headers } = makeContext();
    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "microsoft-teams"),
    );
    const release = detail.releases.find((row: any) => row.installable)!;

    await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "microsoft-teams", {
        methods: [{ methodId: "macos-pkg", channel: "pinned", releaseId: release.id }],
      }),
    );

    expect(db.store.application_installer[0]).toMatchObject({
      version: release.version,
      sha256: release.sha256,
    });
  });

  it("defaults a feed-only method to the latest installable release", async () => {
    const { db, service, headers } = makeContext();

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "nordvpn", {
        methods: [{ methodId: "macos-pkg" }],
      }),
    );

    expect(added.applications[0]).toMatchObject({ created: true });
    expect(db.store.application_installer[0]).toMatchObject({
      source: "manifest",
      sha256: expect.stringMatching(/^[0-9a-f]{64}$/),
    });
  });

  it("refuses a pinned release that is no longer current", async () => {
    const { db, service, headers } = makeContext();
    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace"),
    );
    const release = detail.releases.find((row: any) => row.installable)!;
    const at = new Date("2026-12-01T00:00:00Z");

    db.store.catalogue_release.push({
      id: release.id,
      titleId: release.titleId,
      methodId: release.methodId,
      source: release.source,
      caskToken: release.caskToken,
      version: release.version,
      downloadUrl: release.downloadUrl,
      sha256: release.sha256,
      bundleId: release.bundleId,
      minOsVersion: release.minOsVersion,
      signingTeamId: release.signingTeamId,
      signingTeamIdSource: release.signingTeamIdSource,
      artifact: release.artifact,
      autoUpdates: release.autoUpdates,
      deprecated: release.deprecated,
      disabled: release.disabled,
      deprecationReason: release.deprecationReason,
      uninstall: release.uninstall,
      releaseNotesUrl: release.releaseNotesUrl,
      homepage: release.homepage,
      sourceRevision: release.sourceRevision,
      firstSeenAt: at,
      lastSeenAt: at,
      missingAt: at,
      createdAt: at,
      updatedAt: at,
    });

    await expect(
      runEffect(
        service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
          methods: [{ methodId: "macos-pkg", channel: "pinned", releaseId: release.id }],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("lets a reader see releases but not add one", async () => {
    const { service, headers } = makeContext("member");

    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace"),
    );
    expect(detail.releases.length).toBeGreaterThan(0);

    await expect(
      runEffect(
        service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
          methods: [{ methodId: "macos-pkg", channel: "latest" }],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterprisePermissionDenied);
  });


  it("re-adding a feed method advances or rolls back the existing installer", async () => {
    const { db, service, headers } = makeContext();
    const detail = await runEffect(
      service.getSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace"),
    );
    const current = detail.releases.find((row: any) => row.installable)!;
    const older = {
      ...current,
      id: "zoom-workplace@macos-pkg@7.2.4.1",
      version: "7.2.4.1",
      downloadUrl: "https://cdn.zoom.us/prod/7.2.4.1/arm64/zoomusInstallerFull.pkg",
      sha256: "a".repeat(64),
    };
    const at = new Date();

    for (const release of [older, current])
      db.store.catalogue_release.push({
        id: release.id,
        titleId: release.titleId,
        methodId: release.methodId,
        source: release.source,
        caskToken: release.caskToken,
        version: release.version,
        downloadUrl: release.downloadUrl,
        sha256: release.sha256,
        bundleId: release.bundleId,
        minOsVersion: release.minOsVersion,
        signingTeamId: release.signingTeamId,
        signingTeamIdSource: release.signingTeamIdSource,
        artifact: release.artifact,
        autoUpdates: release.autoUpdates,
        deprecated: release.deprecated,
        disabled: release.disabled,
        deprecationReason: release.deprecationReason,
        uninstall: release.uninstall,
        releaseNotesUrl: release.releaseNotesUrl,
        homepage: release.homepage,
        sourceRevision: release.sourceRevision,
        firstSeenAt: at,
        lastSeenAt: at,
        missingAt: null,
        createdAt: at,
        updatedAt: at,
      });

    const first = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
        methods: [{ methodId: "macos-pkg", channel: "pinned", releaseId: older.id }],
      }),
    );
    const applicationId = first.applications[0]!.id;
    const installerId = db.store.application_installer[0]!.id;

    expect(db.store.application_installer[0]).toMatchObject({
      id: installerId,
      version: "7.2.4.1",
      sha256: "a".repeat(64),
    });

    const second = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
        methods: [{ methodId: "macos-pkg", channel: "latest" }],
      }),
    );

    expect(second.applications).toMatchObject([
      { id: applicationId, created: false, version: current.version },
    ]);
    expect(db.store.application).toHaveLength(1);
    expect(db.store.application_installer).toHaveLength(1);
    expect(db.store.application_installer[0]).toMatchObject({
      id: installerId,
      version: current.version,
      sha256: current.sha256,
    });
  });


  it("derives per-device catalogue state on the application and device pages", async () => {
    const { db, service, headers } = makeContext();

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
        methods: [{ methodId: "macos-pkg", channel: "latest" }],
      }),
    );
    const applicationId = added.applications[0]!.id;

    db.store.application_device.push({ deviceId: "device-1", applicationId });
    db.store.device_application.push({
      deviceId: "device-1",
      organizationId,
      bundleId: "us.zoom.xos",
      name: "Zoom",
      version: "1.0.0",
      shortVersion: "1.0.0",
      hasUpdateAvailable: true,
      isManaged: true,
      lastReportedAt: new Date(),
    });

    const detail = await runEffect(
      service.getApplication(request(headers), organizationId, applicationId),
    );

    expect(detail.catalogueTitleId).toBe("zoom-workplace");
    expect(detail.catalogueSummary).toMatchObject({ total: 1, behind: 1 });
    expect(detail.catalogueDevices?.[0]).toMatchObject({
      deviceId: "device-1",
      installedVersion: "1.0.0",
      state: "behind",
      behind: true,
    });

    const device = await runEffect(
      service.listDeviceApplications(request(headers), organizationId, "device-1"),
    );
    expect(device.catalogue).toMatchObject([
      { applicationId, titleId: "zoom-workplace", installedVersion: "1.0.0", state: "behind" },
    ]);

    const search = await runEffect(
      service.searchSoftwareCatalogue(request(headers), organizationId, { q: "zoom" }),
    );
    expect(search.catalogueUsage).toMatchObject({ devicesBehind: 1, titlesBehind: 1 });
  });

  it("lets a reader see catalogue device state", async () => {
    const { db, service, headers } = makeContext("member");

    const added = await runEffect(
      service.addSoftwareCatalogueTitle(request(headers), organizationId, "zoom-workplace", {
        methods: [{ methodId: "macos-pkg", channel: "latest" }],
      }),
    ).catch(() => undefined);

    // The member cannot add, but with a seeded catalogue application the read
    // paths still return state.
    const applicationId = added?.applications[0]?.id ?? "seeded-app";
    db.store.application.push({
      id: applicationId,
      organizationId,
      name: "Zoom",
      platform: "apple",
      source: "manifest",
      bundleId: "us.zoom.xos",
      version: "7.2.5",
      catalogueTitleId: "zoom-workplace",
      catalogueMethodId: "macos-pkg",
      catalogueTarget: "macos",
      catalogueKind: "apple-pkg",
      availability: "unknown",
      removeOnUnassign: false,
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    db.store.application_device.push({ deviceId: "device-1", applicationId });

    const detail = await runEffect(
      service.getApplication(request(headers), organizationId, applicationId),
    );
    expect(detail.catalogueDevices).toHaveLength(1);
  });

  it("reports an unknown title as missing", async () => {
    const { service, headers } = makeContext();

    await expect(
      runEffect(service.getSoftwareCatalogueTitle(request(headers), organizationId, "not-a-title")),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
  });
});
