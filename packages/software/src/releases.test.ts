import { CATALOGUE_RELEASE_FEED } from "./releases.generated.js";
import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  CATALOGUE_RELEASE_CURATION,
  CATALOGUE_TITLES,
  CatalogueRelease,
  CatalogueReleaseFeed,
  catalogueReleaseIsExpired,
  catalogueReleaseIsStale,
  catalogueReleaseReadiness,
  compareCatalogueVersions,
  latestCatalogueRelease,
  mergeCatalogueReleases,
  parseHomebrewCaskRelease,
  parseInstallomatorTeamId,
} from "./index.js";

const fetchedAt = new Date("2026-12-01T00:00:00.000Z");

const zoomCask = {
  token: "zoom",
  name: ["Zoom"],
  homepage: "https://zoom.us/",
  url: "https://cdn.zoom.us/prod/7.2.5.90525/arm64/zoomusInstallerFull.pkg",
  version: "7.2.5.90525",
  sha256: "4c26ebed8bd29ce258ac9dbe0f2b327fad0a0734246ea588339a2cc5fd10533e",
  artifacts: [
    {
      uninstall: [
        {
          quit: "us.zoom.xos",
          pkgutil: "us.zoom.pkg.videomeeting",
          delete: ["/Applications/zoom.us.app"],
        },
      ],
    },
    { pkg: ["zoomusInstallerFull.pkg"] },
  ],
  depends_on: { macos: { ">=": ["13"] } },
  auto_updates: true,
  deprecated: false,
  disabled: false,
  deprecation_reason: null,
  tap_git_head: "abc123",
};

const zoomCuration = CATALOGUE_RELEASE_CURATION.find((entry) => entry.titleId === "zoom-workplace")!;

const parsedZoom = () => {
  const result = parseHomebrewCaskRelease({
    cask: zoomCask,
    curation: zoomCuration,
    signingTeamId: "BJ4HAAB9B3",
    signingTeamIdSource: "https://example.test/zoom.sh",
    fetchedAt,
  });

  if (!result.ok) throw new Error(result.reason);

  return result.release;
};

describe("Homebrew cask parsing", () => {
  it("reads the release facts the catalogue needs", () => {
    const release = parsedZoom();

    expect(release).toMatchObject({
      titleId: "zoom-workplace",
      methodId: "macos-pkg",
      version: "7.2.5.90525",
      artifact: "pkg",
      bundleId: "us.zoom.xos",
      minOsVersion: "13",
      signingTeamId: "BJ4HAAB9B3",
      autoUpdates: true,
      deprecated: false,
      sourceRevision: "abc123",
    });
    expect(release.sha256).toBe(zoomCask.sha256);
    expect(release.uninstall).toEqual({
      bundleIds: ["us.zoom.xos"],
      pkgutilIds: ["us.zoom.pkg.videomeeting"],
      paths: ["/Applications/zoom.us.app"],
    });
    expect(() => Schema.decodeUnknownSync(CatalogueRelease)(release)).not.toThrow();
  });

  it("rejects a cask without a concrete version or HTTPS URL", () => {
    expect(
      parseHomebrewCaskRelease({
        cask: { ...zoomCask, version: "latest" },
        curation: zoomCuration,
        fetchedAt,
      }).ok,
    ).toBe(false);
    expect(
      parseHomebrewCaskRelease({
        cask: { ...zoomCask, url: "http://example.test/Zoom.pkg" },
        curation: zoomCuration,
        fetchedAt,
      }).ok,
    ).toBe(false);
  });

  it("records no digest when the vendor says no_check", () => {
    const result = parseHomebrewCaskRelease({
      cask: { ...zoomCask, sha256: "no_check" },
      curation: zoomCuration,
      signingTeamId: "BJ4HAAB9B3",
      fetchedAt,
    });

    expect(result.ok && result.release.sha256).toBeNull();
    if (result.ok)
      expect(catalogueReleaseReadiness(result.release).status).toBe("not-installable");
  });

  it("does not install a deprecated, disabled or unsigned release", () => {
    for (const release of [
      { ...parsedZoom(), deprecated: true },
      { ...parsedZoom(), disabled: true },
      { ...parsedZoom(), signingTeamId: null },
      { ...parsedZoom(), artifact: "dmg" as const },
    ])
      expect(catalogueReleaseReadiness(release).status, release.artifact).toBe("not-installable");
  });

  it("extracts the expected team id from an Installomator label", () => {
    expect(
      parseInstallomatorTeamId(
        'zoom)\n    name="zoom.us"\n    expectedTeamID="BJ4HAAB9B3"\n    ;;\n',
      ),
    ).toBe("BJ4HAAB9B3");
    expect(parseInstallomatorTeamId('name="No team"')).toBeNull();
  });
});

describe("release selection and staleness", () => {
  it("compares dotted versions numerically", () => {
    expect(compareCatalogueVersions("7.2.10", "7.2.9")).toBeGreaterThan(0);
    expect(compareCatalogueVersions("16.115.26112215", "16.99.1")).toBeGreaterThan(0);
    expect(compareCatalogueVersions("1.0", "1.0")).toBe(0);
  });

  it("dedupes incoming versions and reports versions upstream dropped", () => {
    const first = parsedZoom();
    const older = { ...first, id: "zoom-workplace@macos-pkg@7.2.4.1", version: "7.2.4.1" };

    const merged = mergeCatalogueReleases([older], [first, first]);

    expect(merged.upserts).toHaveLength(1);
    expect(merged.upserts[0]!.version).toBe("7.2.5.90525");
    expect(merged.missingIds).toEqual([older.id]);
  });

  it("keeps a known digest when a later duplicate does not carry one", () => {
    const first = parsedZoom();
    const merged = mergeCatalogueReleases([], [{ ...first, sha256: null }, first]);

    expect(merged.upserts).toHaveLength(1);
    expect(merged.upserts[0]!.sha256).toBe(first.sha256);
  });

  it("picks the newest release for the latest channel", () => {
    const first = parsedZoom();
    const older = { ...first, id: "zoom-workplace@macos-pkg@7.2.4.1", version: "7.2.4.1" };

    expect(latestCatalogueRelease([older, first])?.version).toBe("7.2.5.90525");
  });

  it("marks a release stale after the feed window and expired after the hard limit", () => {
    const now = new Date("2026-12-10T00:00:00.000Z");

    expect(catalogueReleaseIsStale("2026-12-01T00:00:00.000Z", now, 14)).toBe(false);
    expect(catalogueReleaseIsStale("2026-12-01T00:00:00.000Z", now, 7)).toBe(true);
    expect(catalogueReleaseIsExpired("2026-08-01T00:00:00.000Z", now, 90)).toBe(true);
  });

  it("does not offer a stale release for a new install", () => {
    expect(catalogueReleaseReadiness(parsedZoom(), { stale: true }).status).toBe(
      "not-installable",
    );
    expect(catalogueReleaseReadiness(parsedZoom(), { expired: true }).status).toBe(
      "not-installable",
    );
    expect(catalogueReleaseReadiness(parsedZoom()).status).toBe("ready");
  });
});

describe("bundled release snapshot", () => {
  it("decodes and maps only to real apple-pkg catalogue methods", () => {
    expect(() => Schema.decodeUnknownSync(CatalogueReleaseFeed)(CATALOGUE_RELEASE_FEED)).not.toThrow();

    for (const release of CATALOGUE_RELEASE_FEED.releases) {
      const title = CATALOGUE_TITLES.find((candidate) => candidate.id === release.titleId);

      expect(title, release.titleId).toBeDefined();
      const method = title?.deployments.find((candidate) => candidate.id === release.methodId);

      expect(method, release.id).toMatchObject({
        kind: "apple-pkg",
        target: "macos",
        bundleId: release.bundleId,
      });
      expect(release.downloadUrl).toMatch(/^https:\/\//);
      expect(release.sha256, release.id).toMatch(/^[0-9a-f]{64}$/);
      expect(release.signingTeamId, release.id).toMatch(/^[A-Z0-9]{10}$/);
      expect(release.artifact).toBe("pkg");
    }
  });

  it("maps every curation entry to a real title and method", () => {
    for (const entry of CATALOGUE_RELEASE_CURATION) {
      const title = CATALOGUE_TITLES.find((candidate) => candidate.id === entry.titleId);

      expect(title, entry.titleId).toBeDefined();
      expect(
        title?.deployments.some((method) => method.id === entry.methodId),
        entry.titleId + "/" + entry.methodId,
      ).toBe(true);
    }
  });

  it("has one release per curated title in the offline snapshot", () => {
    const titles = new Set(CATALOGUE_RELEASE_FEED.releases.map((release) => release.titleId));

    for (const entry of CATALOGUE_RELEASE_CURATION) expect(titles, entry.titleId).toContain(entry.titleId);
  });
});
