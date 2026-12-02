/**
 * The persisted software-catalogue release feed.
 *
 * `@mattrax/software` owns the data contract, the upstream parsers and the
 * bundled snapshot. This module owns the database side: loading releases for a
 * title, and refreshing the global feed from Homebrew and Installomator.
 *
 * The feed is global, not tenant-scoped. A tenant's choice to add a title is
 * still tenant-scoped and permission-gated in the API; this module never reads
 * or writes tenant rows.
 */

import { newId } from "@mattrax/crypto";
import { desc, eq } from "drizzle-orm";
import { Effect, Option, Schema } from "effect";
import { HttpClient, HttpClientRequest } from "effect/http";
import {
  CATALOGUE_RELEASE_CURATION,
  CATALOGUE_RELEASE_FEED,
  CATALOGUE_RELEASE_SOURCE_INFO,
  CatalogueUninstallHints,
  DEFAULT_RELEASE_EXPIRED_AFTER_DAYS,
  DEFAULT_RELEASE_STALE_AFTER_DAYS,
  catalogueReleaseId,
  catalogueReleaseIsExpired,
  catalogueReleaseIsStale,
  catalogueReleaseReadiness,
  homebrewCaskUrl,
  installomatorLabelUrl,
  mergeCatalogueReleases,
  parseHomebrewCaskRelease,
  parseInstallomatorTeamId,
} from "@mattrax/software";
import type { CatalogueRelease, CatalogueReleaseCuration } from "@mattrax/software";
import type { EnterpriseDb } from "../schema.ts";
import { schema as s } from "../schema.ts";

const DECODE_UNINSTALL = Schema.decodeUnknownOption(CatalogueUninstallHints);

export type CatalogueReleaseRecord = CatalogueRelease & {
  readonly firstSeenAt: string;
  readonly lastSeenAt: string;
  readonly missingAt: string | null;
};

export type CatalogueReleaseView = CatalogueReleaseRecord & {
  readonly stale: boolean;
  readonly expired: boolean;
  readonly installable: boolean;
  readonly unavailableReason: string | null;
};

export type CatalogueReleaseFeedState = {
  readonly source: (typeof CATALOGUE_RELEASE_SOURCE_INFO)["homebrew-cask"];
  readonly checkedAt: string | null;
  readonly status: "ok" | "partial" | "failed" | "never";
  readonly stale: boolean;
  readonly staleAfterDays: number;
  readonly expiredAfterDays: number;
  readonly origin: "live" | "bundled";
};

export type CatalogueReleaseLoad = {
  readonly releases: ReadonlyArray<CatalogueReleaseView>;
  readonly feed: CatalogueReleaseFeedState;
};

type ReleaseRow = typeof s.catalogueRelease.$inferSelect;

const iso = (value: Date | null | undefined) => (value ? value.toISOString() : null);

const rowToRecord = (row: ReleaseRow): CatalogueReleaseRecord => ({
  id: row.id,
  titleId: row.titleId,
  methodId: row.methodId,
  source: row.source as CatalogueRelease["source"],
  caskToken: row.caskToken,
  version: row.version,
  downloadUrl: row.downloadUrl,
  sha256: row.sha256,
  bundleId: row.bundleId,
  minOsVersion: row.minOsVersion,
  signingTeamId: row.signingTeamId,
  signingTeamIdSource: row.signingTeamIdSource,
  artifact: row.artifact,
  autoUpdates: row.autoUpdates,
  deprecated: row.deprecated,
  disabled: row.disabled,
  deprecationReason: row.deprecationReason,
  uninstall: row.uninstall == null ? null : Option.getOrNull(DECODE_UNINSTALL(row.uninstall)),
  releaseNotesUrl: row.releaseNotesUrl,
  homepage: row.homepage,
  sourceRevision: row.sourceRevision,
  fetchedAt: row.lastSeenAt.toISOString(),
  firstSeenAt: row.firstSeenAt.toISOString(),
  lastSeenAt: row.lastSeenAt.toISOString(),
  missingAt: iso(row.missingAt),
});

const bundledRecords = (): ReadonlyArray<CatalogueReleaseRecord> =>
  CATALOGUE_RELEASE_FEED.releases.map((release) => ({
    ...release,
    // The snapshot has no per-release history; its generation time is the
    // honest "last seen" until a live refresh replaces it.
    firstSeenAt: CATALOGUE_RELEASE_FEED.generatedAt,
    lastSeenAt: CATALOGUE_RELEASE_FEED.generatedAt,
    missingAt: null,
  }));

const view = (
  record: CatalogueReleaseRecord,
  now: Date,
  staleAfterDays: number,
  expiredAfterDays: number,
): CatalogueReleaseView => {
  const stale = catalogueReleaseIsStale(record.lastSeenAt, now, staleAfterDays);
  const expired =
    record.missingAt !== null ||
    catalogueReleaseIsExpired(record.lastSeenAt, now, expiredAfterDays);
  const readiness = catalogueReleaseReadiness(record, { stale, expired });

  return {
    ...record,
    stale,
    expired,
    installable: readiness.status === "ready",
    unavailableReason: readiness.status === "ready" ? null : readiness.reason,
  };
};

const latestRun = (db: EnterpriseDb) =>
  db
    .select()
    .from(s.catalogueFeedRun)
    .orderBy(desc(s.catalogueFeedRun.startedAt))
    .limit(1);

const feedState = (
  run: typeof s.catalogueFeedRun.$inferSelect | undefined,
  now: Date,
  origin: "live" | "bundled",
): CatalogueReleaseFeedState => {
  const checkedAt = run ? iso(run.finishedAt ?? run.startedAt) : CATALOGUE_RELEASE_FEED.generatedAt;
  const staleAfterDays = run ? DEFAULT_RELEASE_STALE_AFTER_DAYS : CATALOGUE_RELEASE_FEED.staleAfterDays;
  const expiredAfterDays = run
    ? DEFAULT_RELEASE_EXPIRED_AFTER_DAYS
    : CATALOGUE_RELEASE_FEED.expiredAfterDays;
  const stale = run
    ? run.status === "failed" || catalogueReleaseIsStale(run.finishedAt ?? run.startedAt, now, staleAfterDays)
    : catalogueReleaseIsStale(CATALOGUE_RELEASE_FEED.generatedAt, now, staleAfterDays);

  return {
    source: CATALOGUE_RELEASE_SOURCE_INFO["homebrew-cask"],
    checkedAt,
    status: run?.status ?? "never",
    stale,
    staleAfterDays,
    expiredAfterDays,
    origin,
  };
};

/**
 * Load the feed for one title, or the deployment-wide state when no title is
 * given. Live rows win; the bundled snapshot fills a method the first refresh
 * has not seen yet, and is the whole feed before any refresh has run.
 */
export const loadCatalogueReleases = (input: {
  readonly db: EnterpriseDb;
  readonly titleId?: string;
  readonly now?: Date;
}): Effect.Effect<CatalogueReleaseLoad, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const runs = yield* latestRun(input.db);
    const run = runs[0];

    const rows = yield* (input.titleId
      ? input.db
          .select()
          .from(s.catalogueRelease)
          .where(eq(s.catalogueRelease.titleId, input.titleId))
      : input.db.select().from(s.catalogueRelease));

    const live = rows.map(rowToRecord);
    const bundled = bundledRecords();

    let selected: ReadonlyArray<CatalogueReleaseRecord> = live;

    if (input.titleId) {
      const curatedMethods = CATALOGUE_RELEASE_CURATION.filter(
        (entry) => entry.titleId === input.titleId,
      );
      const liveMethods = new Set(live.map((release) => release.methodId));
      const fallback = curatedMethods
        .filter((entry) => !liveMethods.has(entry.methodId))
        .flatMap((entry) =>
          bundled.filter(
            (release) =>
              release.titleId === entry.titleId && release.methodId === entry.methodId,
          ),
        );

      selected = [...live, ...fallback];
    } else if (live.length === 0) {
      selected = bundled;
    }

    const state = feedState(run, now, live.length > 0 ? "live" : "bundled");

    return {
      releases: selected.map((release) =>
        view(release, now, state.staleAfterDays, state.expiredAfterDays),
      ),
      feed: state,
    };
  });

export type CatalogueReleaseRefreshFailure = {
  readonly titleId: string;
  readonly methodId: string;
  readonly reason: string;
};

export type CatalogueReleaseRefreshInput = {
  readonly now?: Date;
  readonly startedAt?: Date;
  readonly releases: ReadonlyArray<CatalogueRelease>;
  readonly checked: ReadonlyArray<{ readonly titleId: string; readonly methodId: string }>;
  readonly failures: ReadonlyArray<CatalogueReleaseRefreshFailure>;
  readonly revision?: string | null;
};

export type CatalogueReleaseRefreshResult = {
  readonly status: "ok" | "partial" | "failed";
  readonly titles: number;
  readonly releases: number;
  readonly failures: number;
  readonly runId: string;
};

const failureText = (failures: ReadonlyArray<CatalogueReleaseRefreshFailure>): string | null =>
  failures.length === 0
    ? null
    : failures
        .slice(0, 3)
        .map((failure) => failure.titleId + "/" + failure.methodId + ": " + failure.reason)
        .join("; ")
        .slice(0, 255);

/**
 * Apply a parsed feed to the database and append the run to the audit trail.
 *
 * Entries that failed are deliberately left untouched, so a partial outage
 * cannot mark a vendor's releases as withdrawn. Only a successful check of a
 * title/method sets `missingAt` on versions upstream no longer lists.
 */
export const applyCatalogueReleaseRefresh = (input: {
  readonly db: EnterpriseDb;
  readonly refresh: CatalogueReleaseRefreshInput;
}): Effect.Effect<CatalogueReleaseRefreshResult, unknown> =>
  Effect.gen(function* () {
    const refresh = input.refresh;
    const now = refresh.now ?? new Date();
    const startedAt = refresh.startedAt ?? now;
    const failures = refresh.failures;
    const failed = new Set(failures.map((failure) => failure.titleId + "/" + failure.methodId));
    const status =
      failures.length === 0 ? "ok" : refresh.releases.length > 0 ? "partial" : "failed";
    const titles = new Set(refresh.checked.map((entry) => entry.titleId)).size;
    const runId = "cat_" + newId();

    yield* input.db.transaction((tx) =>
      Effect.gen(function* () {
        yield* tx.insert(s.catalogueFeedRun).values({
          id: runId,
          source: "homebrew-cask",
          status,
          startedAt,
          finishedAt: now,
          titlesSeen: titles,
          releasesSeen: refresh.releases.length,
          failures: failures.length,
          revision: refresh.revision?.slice(0, 64) ?? null,
          error: failureText(failures),
          createdAt: now,
        });

        const touched = new Set<string>();

        for (const entry of refresh.checked) {
          const key = entry.titleId + "/" + entry.methodId;

          if (failed.has(key)) continue;

          touched.add(key);

          // Use the rows for this title/method, not only the incoming ids, so a
          // version upstream dropped is found and marked missing.
          const allRows = yield* tx
            .select()
            .from(s.catalogueRelease)
            .where(eq(s.catalogueRelease.titleId, entry.titleId));

          const scoped = allRows.filter((row) => row.methodId === entry.methodId);
          const existing = scoped.map(rowToRecord);
          const incoming = refresh.releases.filter(
            (release) => release.titleId === entry.titleId && release.methodId === entry.methodId,
          );
          const merged = mergeCatalogueReleases(existing, incoming);

          for (const release of merged.upserts) {
            const current = scoped.find((row) => row.id === release.id);

            if (current) {
              yield* tx
                .update(s.catalogueRelease)
                .set({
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
                  lastSeenAt: now,
                  missingAt: null,
                  updatedAt: now,
                })
                .where(eq(s.catalogueRelease.id, current.id));
            } else {
              yield* tx.insert(s.catalogueRelease).values({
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
                firstSeenAt: now,
                lastSeenAt: now,
                missingAt: null,
                createdAt: now,
                updatedAt: now,
              });
            }
          }

          for (const id of merged.missingIds)
            yield* tx
              .update(s.catalogueRelease)
              .set({ missingAt: now, updatedAt: now })
              .where(eq(s.catalogueRelease.id, id));
        }
      }),
    );

    return {
      status,
      titles,
      releases: refresh.releases.length,
      failures: failures.length,
      runId,
    };
  });

/**
 * A single upstream document fetch with a hard timeout and byte cap. The body
 * is small (a cask is a few kilobytes), so read it as text and bound the length
 * before parsing.
 */
const fetchText = (
  client: HttpClient.HttpClient,
  url: string,
  timeoutMs: number,
  maxBytes: number,
): Effect.Effect<string | null> =>
  Effect.gen(function* () {
    const response = yield* client.execute(HttpClientRequest.get(url));

    if (response.status < 200 || response.status > 299) return null;

    const body = yield* response.text;

    return body.length > maxBytes ? null : body;
  }).pipe(
    Effect.timeoutOrElse({ duration: timeoutMs, orElse: () => Effect.succeed(null) }),
    Effect.catch(() => Effect.succeed(null)),
  );

export const CATALOGUE_RELEASE_FETCH_TIMEOUT_MS = 15_000;

export const CATALOGUE_RELEASE_MAX_CASK_BYTES = 2 * 1_024 * 1_024;

export const CATALOGUE_RELEASE_MAX_LABEL_BYTES = 256 * 1_024;

type ParsedEntry =
  | { readonly ok: true; readonly release: CatalogueRelease; readonly revision: string | null }
  | { readonly ok: false; readonly reason: string };

const loadEntry = (
  client: HttpClient.HttpClient,
  curation: CatalogueReleaseCuration,
  now: Date,
): Effect.Effect<ParsedEntry> =>
  Effect.gen(function* () {
    const caskUrl = homebrewCaskUrl(curation.caskToken);
    const labelUrl = installomatorLabelUrl(curation.label);

    const [caskText, labelText] = yield* Effect.all(
      [
        fetchText(client, caskUrl, CATALOGUE_RELEASE_FETCH_TIMEOUT_MS, CATALOGUE_RELEASE_MAX_CASK_BYTES),
        fetchText(
          client,
          labelUrl,
          CATALOGUE_RELEASE_FETCH_TIMEOUT_MS,
          CATALOGUE_RELEASE_MAX_LABEL_BYTES,
        ),
      ],
      { concurrency: 2 },
    );

    if (!caskText)
      return { ok: false, reason: "the Homebrew cask could not be fetched" } as const;

    let cask: unknown;

    try {
      cask = JSON.parse(caskText);
    } catch {
      return { ok: false, reason: "the Homebrew cask was not valid JSON" } as const;
    }

    const signingTeamId = labelText ? parseInstallomatorTeamId(labelText) : null;
    const parsed = parseHomebrewCaskRelease({
      cask,
      curation,
      signingTeamId,
      signingTeamIdSource: signingTeamId ? labelUrl : null,
      fetchedAt: now,
      sourceUrl: caskUrl,
    });

    return parsed.ok
      ? {
          ok: true as const,
          release: parsed.release,
          revision: parsed.release.sourceRevision,
        }
      : { ok: false, reason: parsed.reason };
  });

/**
 * Fetch every curated cask and apply the result. A failed cask never aborts the
 * run: it becomes a partial refresh, and its previous releases stay current.
 * Never throws for an upstream problem; only a database failure propagates.
 */
export const refreshCatalogueReleases = (input: {
  readonly db: EnterpriseDb;
  readonly httpClient: HttpClient.HttpClient;
  readonly now?: Date;
  readonly curation?: ReadonlyArray<CatalogueReleaseCuration>;
}): Effect.Effect<CatalogueReleaseRefreshResult, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const startedAt = now;
    const curation = input.curation ?? CATALOGUE_RELEASE_CURATION;
    const results = yield* Effect.forEach(
      curation,
      (entry) =>
        loadEntry(input.httpClient, entry, now).pipe(
          Effect.map((result) => ({ entry, result })),
        ),
      { concurrency: 4 },
    );

    const releases = results.flatMap(({ result }) => (result.ok ? [result.release] : []));
    const failures = results.flatMap(({ entry, result }) =>
      result.ok
        ? []
        : [
            {
              titleId: entry.titleId,
              methodId: entry.methodId,
              reason: result.reason,
            },
          ],
    );
    const revision =
      results
        .map(({ result }) => (result.ok ? result.revision : null))
        .find((value): value is string => Boolean(value)) ?? null;

    return yield* applyCatalogueReleaseRefresh({
      db: input.db,
      refresh: {
        now,
        startedAt,
        releases,
        checked: curation.map((entry) => ({
          titleId: entry.titleId,
          methodId: entry.methodId,
        })),
        failures,
        revision,
      },
    });
  });

/** The release a tenant selected, or the newest one that can be installed. */
export const selectCatalogueRelease = (input: {
  readonly releases: ReadonlyArray<CatalogueReleaseView>;
  readonly titleId: string;
  readonly methodId: string;
  readonly releaseId?: string | null;
  readonly channel?: "latest" | "pinned" | null;
}):
  | { readonly ok: true; readonly release: CatalogueReleaseView }
  | { readonly ok: false; readonly problem: string } => {
  const candidates = input.releases.filter(
    (release) => release.titleId === input.titleId && release.methodId === input.methodId,
  );

  if (input.releaseId) {
    const chosen = candidates.find((release) => release.id === input.releaseId);

    if (!chosen)
      return {
        ok: false,
        problem:
          "That release is not available for this method. Refresh the catalogue and try again.",
      };

    return chosen.installable
      ? { ok: true, release: chosen }
      : {
          ok: false,
          problem: chosen.unavailableReason ?? "The release cannot be installed.",
        };
  }

  const installable = candidates
    .filter((release) => release.installable)
    .sort((left, right) => right.version.localeCompare(left.version, "en", { numeric: true }));

  const latest = installable[0];

  return latest
    ? { ok: true, release: latest }
    : {
        ok: false,
        problem:
          "No installable release is available for this method. The catalogue feed may be stale, or the vendor publishes no hash/signing identity.",
      };
};

export { catalogueReleaseId };
