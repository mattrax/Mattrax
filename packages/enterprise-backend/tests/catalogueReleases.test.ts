import { HttpClient, HttpClientResponse } from "effect/http";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { CatalogueRelease } from "@mattrax/software";
import {
  applyCatalogueReleaseRefresh,
  loadCatalogueReleases,
  refreshCatalogueReleases,
} from "../src/Catalogue/releases.ts";
import { makeDb, runEffect } from "./helpers.js";

const now = new Date("2026-12-01T12:00:00.000Z");

const release = (overrides: Partial<CatalogueRelease> = {}): CatalogueRelease => ({
  id: "zoom-workplace@macos-pkg@7.2.5.90525",
  titleId: "zoom-workplace",
  methodId: "macos-pkg",
  source: "homebrew-cask",
  caskToken: "zoom",
  version: "7.2.5.90525",
  downloadUrl: "https://cdn.zoom.us/prod/7.2.5.90525/arm64/zoomusInstallerFull.pkg",
  sha256: "4c26ebed8bd29ce258ac9dbe0f2b327fad0a0734246ea588339a2cc5fd10533e",
  bundleId: "us.zoom.xos",
  minOsVersion: "13",
  signingTeamId: "BJ4HAAB9B3",
  signingTeamIdSource: "https://example.test/zoom.sh",
  artifact: "pkg",
  autoUpdates: true,
  deprecated: false,
  disabled: false,
  deprecationReason: null,
  uninstall: { bundleIds: ["us.zoom.xos"], pkgutilIds: [], paths: [] },
  releaseNotesUrl: null,
  homepage: "https://zoom.us/",
  sourceRevision: "abc123",
  fetchedAt: now.toISOString(),
  ...overrides,
});

const checked = [{ titleId: "zoom-workplace", methodId: "macos-pkg" }];

const apply = (
  db: ReturnType<typeof makeDb>,
  input: {
    releases?: ReadonlyArray<CatalogueRelease>;
    failures?: ReadonlyArray<{ titleId: string; methodId: string; reason: string }>;
    at?: Date;
  } = {},
) =>
  runEffect(
    applyCatalogueReleaseRefresh({
      db,
      refresh: {
        now: input.at ?? now,
        startedAt: input.at ?? now,
        releases: input.releases ?? [release()],
        checked,
        failures: input.failures ?? [],
        revision: "tap-revision",
      },
    }),
  );

const load = (db: ReturnType<typeof makeDb>, at: Date = now) =>
  runEffect(loadCatalogueReleases({ db, titleId: "zoom-workplace", now: at }));

describe("catalogue release refresh", () => {
  it("stores a release and records a successful run", async () => {
    const db = makeDb();

    const result = await apply(db);

    expect(result).toMatchObject({ status: "ok", titles: 1, releases: 1, failures: 0 });
    expect(db.store.catalogue_release).toHaveLength(1);
    expect(db.store.catalogue_release[0]).toMatchObject({
      id: "zoom-workplace@macos-pkg@7.2.5.90525",
      sha256: "4c26ebed8bd29ce258ac9dbe0f2b327fad0a0734246ea588339a2cc5fd10533e",
      missingAt: null,
    });
    expect(db.store.catalogue_feed_run).toHaveLength(1);
    expect(db.store.catalogue_feed_run[0]).toMatchObject({
      status: "ok",
      titlesSeen: 1,
      releasesSeen: 1,
      revision: "tap-revision",
    });

    const loaded = await load(db);

    expect(loaded.feed).toMatchObject({ origin: "live", status: "ok", stale: false });
    expect(loaded.releases).toHaveLength(1);
    expect(loaded.releases[0]).toMatchObject({ installable: true, stale: false });
  });

  it("is idempotent for the same version", async () => {
    const db = makeDb();

    await apply(db);
    await apply(db, { at: new Date("2026-12-02T12:00:00.000Z") });

    expect(db.store.catalogue_release).toHaveLength(1);
    expect(db.store.catalogue_feed_run).toHaveLength(2);
    expect(db.store.catalogue_release[0]!.missingAt).toBeNull();
    // The first observation is retained; the second only advances lastSeen.
    expect(db.store.catalogue_release[0]!.firstSeenAt).toEqual(now);
    expect(db.store.catalogue_release[0]!.lastSeenAt).toEqual(
      new Date("2026-12-02T12:00:00.000Z"),
    );
  });

  it("adds a new version without deleting the previous one", async () => {
    const db = makeDb();

    await apply(db);
    await apply(db, {
      at: new Date("2026-12-02T12:00:00.000Z"),
      releases: [
        release(),
        release({
          id: "zoom-workplace@macos-pkg@7.2.6.1",
          version: "7.2.6.1",
        }),
      ],
    });

    expect(db.store.catalogue_release).toHaveLength(2);
    expect(db.store.catalogue_release.every((row: any) => row.missingAt === null)).toBe(true);

    const loaded = await load(db, new Date("2026-12-02T12:00:00.000Z"));

    expect(loaded.releases.map((row) => row.version).sort()).toEqual(["7.2.5.90525", "7.2.6.1"]);
  });

  it("marks a version missing when upstream no longer lists it", async () => {
    const db = makeDb();

    await apply(db);
    await apply(db, {
      at: new Date("2026-12-02T12:00:00.000Z"),
      releases: [],
    });

    expect(db.store.catalogue_release[0]!.missingAt).toEqual(
      new Date("2026-12-02T12:00:00.000Z"),
    );

    const loaded = await load(db, new Date("2026-12-02T12:00:00.000Z"));

    expect(loaded.releases[0]).toMatchObject({ installable: false, expired: true });
    expect(loaded.releases[0]!.unavailableReason).toContain("no longer in the current feed");
  });

  it("keeps the last known releases when a refresh fails", async () => {
    const db = makeDb();

    await apply(db);
    const result = await apply(db, {
      at: new Date("2026-12-02T12:00:00.000Z"),
      releases: [],
      failures: [
        { titleId: "zoom-workplace", methodId: "macos-pkg", reason: "HTTP 503" },
      ],
    });

    expect(result).toMatchObject({ status: "failed", failures: 1 });
    expect(db.store.catalogue_release[0]!.missingAt).toBeNull();

    const loaded = await load(db, new Date("2026-12-02T12:00:00.000Z"));

    expect(loaded.feed).toMatchObject({ status: "failed", stale: true });
    expect(loaded.releases[0]).toMatchObject({ installable: true, missingAt: null });
  });

  it("does not mark a failed entry's versions missing on a partial refresh", async () => {
    const db = makeDb();

    await apply(db);
    await apply(db, {
      at: new Date("2026-12-02T12:00:00.000Z"),
      releases: [
        release({
          titleId: "microsoft-teams",
          methodId: "macos-pkg",
          id: "microsoft-teams@macos-pkg@1.2.3",
          bundleId: "com.microsoft.teams2",
        }),
      ],
      failures: [
        { titleId: "zoom-workplace", methodId: "macos-pkg", reason: "timeout" },
      ],
    });

    const zoom = db.store.catalogue_release.find(
      (row: any) => row.titleId === "zoom-workplace",
    );

    expect(zoom!.missingAt).toBeNull();
  });

  it("falls back to the bundled snapshot before any refresh has run", async () => {
    const db = makeDb();

    const loaded = await load(db);

    expect(loaded.feed.origin).toBe("bundled");
    expect(loaded.feed.status).toBe("never");
    expect(loaded.releases.length).toBeGreaterThan(0);
    expect(loaded.releases.every((row) => row.installable)).toBe(true);
  });

  it("reports a release as stale once the feed window has passed", async () => {
    const db = makeDb();

    await apply(db);

    const loaded = await load(db, new Date("2027-01-15T12:00:00.000Z"));

    expect(loaded.feed.stale).toBe(true);
    expect(loaded.releases[0]).toMatchObject({ installable: false, stale: true });
  });

  it("scopes release rows to the requested title", async () => {
    const db = makeDb();

    await apply(db);
    await apply(db, {
      at: new Date("2026-12-02T12:00:00.000Z"),
      releases: [
        release({
          titleId: "microsoft-teams",
          methodId: "macos-pkg",
          id: "microsoft-teams@macos-pkg@1.2.3",
          bundleId: "com.microsoft.teams2",
        }),
      ],
    });

    const loaded = await load(db);

    expect(loaded.releases.every((row) => row.titleId === "zoom-workplace")).toBe(true);
  });
});

describe("catalogue release upstream fetch", () => {
  const cask = {
    token: "zoom",
    name: ["Zoom"],
    homepage: "https://zoom.us/",
    url: "https://cdn.zoom.us/prod/7.2.5.90525/arm64/zoomusInstallerFull.pkg",
    version: "7.2.5.90525",
    sha256: "4c26ebed8bd29ce258ac9dbe0f2b327fad0a0734246ea588339a2cc5fd10533e",
    artifacts: [{ pkg: ["zoomusInstallerFull.pkg"] }],
    depends_on: { macos: { ">=": ["13"] } },
    auto_updates: true,
    deprecated: false,
    disabled: false,
    deprecation_reason: null,
    tap_git_head: "abc123",
  };

  const client = (failCasks: ReadonlyArray<string> = []) =>
    HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          request.url.endsWith(".json")
            ? failCasks.some((token) => request.url.includes("/" + token + ".json"))
              ? new Response("upstream unavailable", { status: 503 })
              : new Response(JSON.stringify(cask), { status: 200 })
            : new Response('zoom)\n    expectedTeamID="BJ4HAAB9B3"\n', { status: 200 }),
        ),
      ),
    );

  it("fetches, parses and applies a curated cask", async () => {
    const db = makeDb();
    const curation = [
      { titleId: "zoom-workplace", methodId: "macos-pkg", caskToken: "zoom", label: "zoom", bundleId: "us.zoom.xos" },
    ];

    const result = await runEffect(
      refreshCatalogueReleases({ db, httpClient: client(), curation, now }),
    );

    expect(result).toMatchObject({ status: "ok", releases: 1 });
    expect(db.store.catalogue_release[0]).toMatchObject({
      version: "7.2.5.90525",
      signingTeamId: "BJ4HAAB9B3",
    });
  });

  it("records a failed upstream as a failed run without throwing", async () => {
    const db = makeDb();
    const curation = [
      { titleId: "zoom-workplace", methodId: "macos-pkg", caskToken: "zoom", label: "zoom", bundleId: "us.zoom.xos" },
    ];

    const result = await runEffect(
      refreshCatalogueReleases({ db, httpClient: client(["zoom"]), curation, now }),
    );

    expect(result).toMatchObject({ status: "failed", releases: 0, failures: 1 });
    expect(db.store.catalogue_feed_run[0]).toMatchObject({ status: "failed" });
    expect(db.store.catalogue_release).toHaveLength(0);
  });
});
