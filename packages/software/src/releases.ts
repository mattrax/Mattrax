import { Schema } from "effect";

/**
 * Versioned release data for the curated macOS catalogue.
 *
 * The hand-written catalogue in `titles.ts` records stable facts (vendor,
 * identifiers, delivery method). It deliberately contains no versions, hashes or
 * download URLs, because those change with every vendor release. This module is
 * the other half: a release feed generated from upstream metadata and refreshed
 * by a scheduled job, keyed back to the same title and method ids.
 *
 * The feed does not replace the delivery pipeline. A release becomes an
 * installer row on the existing catalogue application, with the version, URL
 * and SHA-256 the vendor published, and the existing Apple
 * `InstallEnterpriseApplication` path carries it to the device.
 *
 * Two upstreams are combined:
 *
 * - Homebrew's public cask API supplies the version, download URL, SHA-256,
 *   minimum macOS version, package artifact, deprecation state and uninstall
 *   hints. It is BSD-2-Clause licensed.
 * - Installomator labels supply the expected Developer ID team identifier.
 *   They are Apache-2.0 licensed. Homebrew metadata has no signing identity, so
 *   without this an administrator would have no way to audit which team signed
 *   the package.
 *
 * Only PKG releases with a real digest and an expected team id are considered
 * installable. A DMG or ZIP needs repackaging, a `no_check` cask has no bytes to
 * pin, and a package without a signing identity cannot be checked against a
 * vendor's published team. Those releases are still recorded so the version and
 * provenance are visible, but the add flow refuses them.
 */

export { CATALOGUE_RELEASE_FEED } from "./releases.generated.js";

export const CATALOGUE_RELEASE_SOURCES = ["homebrew-cask", "installomator"] as const;

export const CatalogueReleaseSource = Schema.Literals(CATALOGUE_RELEASE_SOURCES);

export type CatalogueReleaseSource = typeof CatalogueReleaseSource.Type;

export const CATALOGUE_RELEASE_SOURCE_INFO: Readonly<
  Record<CatalogueReleaseSource, { readonly name: string; readonly url: string; readonly license: string }>
> = {
  "homebrew-cask": {
    name: "Homebrew Cask API",
    url: "https://formulae.brew.sh/api/cask/",
    license: "BSD-2-Clause",
  },
  installomator: {
    name: "Installomator labels",
    url: "https://github.com/Installomator/Installomator/tree/main/fragments/labels",
    license: "Apache-2.0",
  },
};

export const CATALOGUE_RELEASE_ARTIFACTS = ["pkg", "dmg", "zip", "unknown"] as const;

export const CatalogueReleaseArtifact = Schema.Literals(CATALOGUE_RELEASE_ARTIFACTS);

export type CatalogueReleaseArtifact = typeof CatalogueReleaseArtifact.Type;

/**
 * Uninstall hints published by the cask. They are recorded for audit and for a
 * future removal workflow (#562); the catalogue must not claim it can uninstall
 * a title today, because Apple removal still shares the #562 limitation.
 */
export const CatalogueUninstallHints = Schema.Struct({
  /** Bundle identifiers the vendor tells Homebrew to quit before removal. */
  bundleIds: Schema.Array(Schema.String),
  /** Package receipts Homebrew would forget. */
  pkgutilIds: Schema.Array(Schema.String),
  /** Files the cask's uninstall stanza deletes. */
  paths: Schema.Array(Schema.String),
});

export type CatalogueUninstallHints = typeof CatalogueUninstallHints.Type;

/**
 * One concrete release of one catalogue method.
 *
 * `id` is stable for a title, method and version. A new version therefore adds
 * a row instead of replacing the previous release, which keeps rollback and
 * audit possible.
 */
export const CatalogueRelease = Schema.Struct({
  id: Schema.String,
  titleId: Schema.String,
  methodId: Schema.String,
  source: CatalogueReleaseSource,
  /** Homebrew cask token, useful when re-checking upstream by hand. */
  caskToken: Schema.String,
  version: Schema.String,
  downloadUrl: Schema.String,
  /** Lower-case SHA-256 hex, or null when upstream publishes no digest. */
  sha256: Schema.NullOr(Schema.String),
  /** Bundle identifier the MDM inventory reconciles against. */
  bundleId: Schema.String,
  /** Minimum macOS version, for example "14" or "14.2.1". */
  minOsVersion: Schema.NullOr(Schema.String),
  /** Developer ID team the vendor's package should be signed by, if known. */
  signingTeamId: Schema.NullOr(Schema.String),
  /** Where the signing identity came from, normally the Installomator label. */
  signingTeamIdSource: Schema.NullOr(Schema.String),
  artifact: CatalogueReleaseArtifact,
  /** The app updates itself outside Mattrax; never report it as "current". */
  autoUpdates: Schema.Boolean,
  deprecated: Schema.Boolean,
  disabled: Schema.Boolean,
  deprecationReason: Schema.NullOr(Schema.String),
  uninstall: Schema.NullOr(CatalogueUninstallHints),
  releaseNotesUrl: Schema.NullOr(Schema.String),
  homepage: Schema.NullOr(Schema.String),
  /** Homebrew tap commit the cask metadata came from, when supplied. */
  sourceRevision: Schema.NullOr(Schema.String),
  /** When this release was fetched from upstream (ISO 8601). */
  fetchedAt: Schema.String,
});

export type CatalogueRelease = typeof CatalogueRelease.Type;

export const CatalogueReleaseFeed = Schema.Struct({
  version: Schema.Literal(1),
  generatedAt: Schema.String,
  staleAfterDays: Schema.Number,
  expiredAfterDays: Schema.Number,
  sources: Schema.Array(
    Schema.Struct({
      id: CatalogueReleaseSource,
      name: Schema.String,
      url: Schema.String,
      license: Schema.String,
      revision: Schema.optional(Schema.NullOr(Schema.String)),
    }),
  ),
  releases: Schema.Array(CatalogueRelease),
});

export type CatalogueReleaseFeed = typeof CatalogueReleaseFeed.Type;

/**
 * Which existing catalogue title and method a cask feeds.
 *
 * This is the only curated part: the title/method/bundle identity is editorial,
 * while the version, URL and digest are fetched. The label slug is the
 * Installomator file that publishes the expected Developer ID team.
 */
export const CatalogueReleaseCuration = Schema.Struct({
  titleId: Schema.String,
  methodId: Schema.String,
  caskToken: Schema.String,
  /** Installomator label file name without `.sh`. */
  label: Schema.String,
  bundleId: Schema.String,
});

export type CatalogueReleaseCuration = typeof CatalogueReleaseCuration.Type;

export const CATALOGUE_RELEASE_CURATION: ReadonlyArray<CatalogueReleaseCuration> = [
  {
    titleId: "zoom-workplace",
    methodId: "macos-pkg",
    caskToken: "zoom",
    label: "zoom",
    bundleId: "us.zoom.xos",
  },
  {
    titleId: "microsoft-teams",
    methodId: "macos-pkg",
    caskToken: "microsoft-teams",
    label: "microsoftteamsnew",
    bundleId: "com.microsoft.teams2",
  },
  {
    titleId: "microsoft-365-apps",
    methodId: "macos-pkg",
    caskToken: "microsoft-office",
    label: "microsoftoffice365",
    bundleId: "com.microsoft.Word",
  },
  {
    titleId: "tailscale",
    methodId: "macos-pkg",
    caskToken: "tailscale-app",
    label: "tailscale",
    bundleId: "io.tailscale.ipn.macos",
  },
  {
    titleId: "nordvpn",
    methodId: "macos-pkg",
    caskToken: "nordvpn",
    label: "nordvpn",
    bundleId: "com.nordvpn.macos",
  },
  {
    titleId: "teamviewer",
    methodId: "macos-pkg",
    caskToken: "teamviewer",
    label: "teamviewer",
    bundleId: "com.teamviewer.TeamViewer",
  },
  {
    titleId: "microsoft-onedrive",
    methodId: "macos-pkg",
    caskToken: "onedrive",
    label: "microsoftonedrive",
    bundleId: "com.microsoft.OneDrive",
  },
];

export const HOMEBREW_CASK_API = "https://formulae.brew.sh/api/cask/";

export const INSTALLOMATOR_LABEL_BASE =
  "https://raw.githubusercontent.com/Installomator/Installomator/main/fragments/labels/";

export const DEFAULT_RELEASE_STALE_AFTER_DAYS = 14;

/**
 * A release that upstream has not published for this long is not offered for a
 * new install even though the row is retained for audit and rollback. The feed
 * is refreshed daily, so this is a deliberately generous backstop for a feed
 * that has failed for weeks.
 */
export const DEFAULT_RELEASE_EXPIRED_AFTER_DAYS = 90;

export const homebrewCaskUrl = (caskToken: string) => HOMEBREW_CASK_API + caskToken + ".json";

export const installomatorLabelUrl = (label: string) => INSTALLOMATOR_LABEL_BASE + label + ".sh";

export const catalogueReleaseId = (titleId: string, methodId: string, version: string) =>
  titleId + "@" + methodId + "@" + version;

/** Whether a value is a usable SHA-256 digest rather than `no_check`. */
export const isCatalogueSha256 = (value: string | null | undefined): value is string =>
  typeof value === "string" && /^[0-9a-f]{64}$/i.test(value);

const normaliseDigest = (value: unknown): string | null => {
  if (typeof value !== "string") return null;

  const trimmed = value.trim().toLowerCase();

  return isCatalogueSha256(trimmed) ? trimmed : null;
};

const asArray = (value: unknown): ReadonlyArray<unknown> => {
  if (value === undefined || value === null) return [];
  if (Array.isArray(value)) return value;
  return [value];
};

const strings = (value: unknown): ReadonlyArray<string> =>
  asArray(value).flatMap((entry) => (typeof entry === "string" && entry.trim() ? [entry.trim()] : []));

const record = (value: unknown): typeof Schema.JsonObject.Type | undefined =>
  value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as typeof Schema.JsonObject.Type)
    : undefined;

const firstString = (value: unknown): string | null => {
  const first = strings(value)[0];

  return first ?? null;
};

/**
 * Homebrew's cask JSON omits the signing identity, but its artifacts and
 * dependency blocks are the authoritative release facts we need. Decode only
 * the fields this module reads; unknown fields stay ignored.
 */
const HomebrewCask = Schema.Struct({
  token: Schema.String,
  name: Schema.optional(Schema.Array(Schema.String)),
  homepage: Schema.optional(Schema.String),
  url: Schema.optional(Schema.String),
  version: Schema.optional(Schema.String),
  sha256: Schema.optional(Schema.String),
  artifacts: Schema.optional(Schema.Array(Schema.Unknown)),
  depends_on: Schema.optional(Schema.Struct({ macos: Schema.optional(Schema.Unknown) })),
  auto_updates: Schema.optional(Schema.NullOr(Schema.Boolean)),
  deprecated: Schema.optional(Schema.NullOr(Schema.Boolean)),
  disabled: Schema.optional(Schema.NullOr(Schema.Boolean)),
  deprecation_reason: Schema.optional(Schema.NullOr(Schema.String)),
  tap_git_head: Schema.optional(Schema.NullOr(Schema.String)),
});

export type ParsedHomebrewCask = typeof HomebrewCask.Type;

const decodeCask = (cask: unknown): ParsedHomebrewCask | undefined => {
  try {
    return Schema.decodeUnknownSync(HomebrewCask)(cask);
  } catch {
    return undefined;
  }
};

/** Extract the expected Developer ID team from an Installomator label. */
export const parseInstallomatorTeamId = (label: string): string | null => {
  const match = label.match(/^[ \t]*expectedTeamID=["']?([A-Z0-9]{10})["']?[ \t]*$/m);

  return match?.[1] ?? null;
};

const artifactInfo = (artifacts: ReadonlyArray<unknown>) => {
  let artifact: CatalogueReleaseArtifact = "unknown";
  let uninstall: CatalogueUninstallHints | null = null;

  for (const entry of artifacts) {
    const value = record(entry);

    if (!value) continue;

    if (value.pkg) {
      artifact = "pkg";
      continue;
    }

    if (value.app) {
      if (artifact === "unknown") artifact = "dmg";
      continue;
    }

    if (value.uninstall) {
      const hints = asArray(value.uninstall).flatMap((item) => {
        const stanza = record(item);

        return stanza ? [stanza] : [];
      });

      uninstall = {
        bundleIds: [
          ...new Set(hints.flatMap((stanza) => strings(stanza.quit))),
        ],
        pkgutilIds: [
          ...new Set(hints.flatMap((stanza) => strings(stanza.pkgutil))),
        ],
        paths: [...new Set(hints.flatMap((stanza) => strings(stanza.delete)))],
      };
    }
  }

  return { artifact, uninstall };
};

const minOsVersion = (dependsOn: ParsedHomebrewCask["depends_on"]): string | null => {
  const macos = record(dependsOn?.macos);

  if (!macos) return null;

  // Homebrew uses { ">=": ["14"] } today; accept a bare value as well so a
  // format change degrades to a missing minimum instead of a bad one.
  const value = macos[">="] ?? macos[">"] ?? macos["="];

  return firstString(value);
};

const usefulVersion = (value: string | undefined): string | null => {
  const version = value?.trim();

  if (!version || version === "latest" || version.length > 128) return null;

  // Homebrew sometimes appends a build/UUID after a comma (Edge). The package's
  // user-facing version is the first segment; the raw string stays in the
  // source revision if it matters.
  return (version.split(",")[0] ?? version).trim() || null;
};

/**
 * Turn a Homebrew cask document into a release row, or return a reason why the
 * document cannot be represented.
 */
export const parseHomebrewCaskRelease = (input: {
  readonly cask: unknown;
  readonly curation: CatalogueReleaseCuration;
  readonly signingTeamId?: string | null;
  readonly signingTeamIdSource?: string | null;
  readonly fetchedAt: Date | string;
  readonly sourceUrl?: string;
}): { readonly ok: true; readonly release: CatalogueRelease } | { readonly ok: false; readonly reason: string } => {
  const cask = decodeCask(input.cask);

  if (!cask) return { ok: false, reason: "cask JSON does not match the expected shape" };

  if (cask.token !== input.curation.caskToken)
    return { ok: false, reason: "cask token does not match the curated mapping" };

  const version = usefulVersion(cask.version);

  if (!version) return { ok: false, reason: "cask does not publish a concrete version" };

  const downloadUrl = cask.url?.trim();

  if (!downloadUrl || !downloadUrl.startsWith("https://"))
    return { ok: false, reason: "cask does not publish an HTTPS download URL" };

  const { artifact, uninstall } = artifactInfo(cask.artifacts ?? []);
  const fetchedAt =
    typeof input.fetchedAt === "string" ? input.fetchedAt : input.fetchedAt.toISOString();

  return {
    ok: true,
    release: {
      id: catalogueReleaseId(input.curation.titleId, input.curation.methodId, version),
      titleId: input.curation.titleId,
      methodId: input.curation.methodId,
      source: "homebrew-cask",
      caskToken: input.curation.caskToken,
      version,
      downloadUrl,
      sha256: normaliseDigest(cask.sha256),
      bundleId: input.curation.bundleId,
      minOsVersion: minOsVersion(cask.depends_on),
      signingTeamId: input.signingTeamId ?? null,
      signingTeamIdSource: input.signingTeamId ? (input.signingTeamIdSource ?? null) : null,
      artifact,
      autoUpdates: cask.auto_updates === true,
      deprecated: cask.deprecated === true,
      disabled: cask.disabled === true,
      deprecationReason: cask.deprecation_reason ?? null,
      uninstall,
      releaseNotesUrl: null,
      homepage: cask.homepage ?? null,
      sourceRevision: cask.tap_git_head ?? null,
      fetchedAt,
    },
  };
};

/** Version comparison for catalogue releases; numeric segments compare as numbers. */
export const compareCatalogueVersions = (left: string, right: string): number => {
  const split = (value: string) => value.split(/[^0-9a-zA-Z]+/).filter(Boolean);
  const leftParts = split(left);
  const rightParts = split(right);

  for (let index = 0; index < Math.max(leftParts.length, rightParts.length); index++) {
    const a = leftParts[index];
    const b = rightParts[index];

    if (a === undefined) return -1;
    if (b === undefined) return 1;
    if (a === b) continue;

    const aNumber = /^\d+$/.test(a) ? Number(a) : Number.NaN;
    const bNumber = /^\d+$/.test(b) ? Number(b) : Number.NaN;

    if (Number.isFinite(aNumber) && Number.isFinite(bNumber) && aNumber !== bNumber)
      return aNumber < bNumber ? -1 : 1;

    return a.localeCompare(b, "en", { numeric: true });
  }

  return 0;
};

/** Newest release first, then stable ordering for deterministic feeds. */
export const sortCatalogueReleases = (
  releases: ReadonlyArray<CatalogueRelease>,
): ReadonlyArray<CatalogueRelease> =>
  [...releases].sort(
    (left, right) =>
      left.titleId.localeCompare(right.titleId) ||
      left.methodId.localeCompare(right.methodId) ||
      compareCatalogueVersions(right.version, left.version) ||
      left.id.localeCompare(right.id),
  );

export const releaseIdentity = (release: CatalogueRelease) => release.id;

/**
 * Collapse duplicate release rows and report which previous rows upstream no
 * longer lists. A duplicate with a digest wins over one without so a transient
 * `no_check` does not erase a known hash.
 */
export type CatalogueReleaseMerge = {
  readonly upserts: ReadonlyArray<CatalogueRelease>;
  readonly missingIds: ReadonlyArray<string>;
};

export const mergeCatalogueReleases = (
  existing: ReadonlyArray<CatalogueRelease>,
  incoming: ReadonlyArray<CatalogueRelease>,
): CatalogueReleaseMerge => {
  const byId = new Map<string, CatalogueRelease>();

  for (const release of incoming) {
    const current = byId.get(release.id);

    if (!current || (!current.sha256 && release.sha256)) byId.set(release.id, release);
  }

  const existingIds = new Set(existing.map(releaseIdentity));

  return {
    upserts: sortCatalogueReleases([...byId.values()]),
    missingIds: existing.flatMap((release) =>
      existingIds.has(release.id) && !byId.has(release.id) ? [releaseIdentity(release)] : [],
    ),
  };
};

export const releasesForMethod = (
  releases: ReadonlyArray<CatalogueRelease>,
  titleId: string,
  methodId: string,
): ReadonlyArray<CatalogueRelease> =>
  releases.filter((release) => release.titleId === titleId && release.methodId === methodId);

export const latestCatalogueRelease = (
  releases: ReadonlyArray<CatalogueRelease>,
): CatalogueRelease | undefined =>
  [...releases].sort((left, right) => compareCatalogueVersions(right.version, left.version))[0];

export type CatalogueReleaseReadiness =
  | { readonly status: "ready"; readonly label: string }
  | { readonly status: "not-installable"; readonly label: string; readonly reason: string };

/**
 * Whether a release can be turned into a managed installer today.
 *
 * The checks are deliberately strict. A feed row that cannot be hash-pinned or
 * cannot be tied to a vendor team is still shown with its version, but the add
 * flow refuses it instead of creating an unpinned install.
 */
export const catalogueReleaseReadiness = (
  release: CatalogueRelease,
  options: {
    readonly stale?: boolean;
    readonly expired?: boolean;
    readonly missing?: boolean;
  } = {},
): CatalogueReleaseReadiness => {
  if (release.disabled)
    return {
      status: "not-installable",
      label: "Withdrawn",
      reason: "The vendor has disabled this cask, so no new install is offered.",
    };

  if (release.deprecated)
    return {
      status: "not-installable",
      label: "Deprecated",
      reason: release.deprecationReason ?? "The vendor deprecated this release.",
    };

  if (release.artifact !== "pkg")
    return {
      status: "not-installable",
      label: "Not a PKG",
      reason:
        "This release is a DMG or ZIP. It needs repackaging into a signed PKG before the Apple MDM channel can install it.",
    };

  if (!isCatalogueSha256(release.sha256))
    return {
      status: "not-installable",
      label: "No digest",
      reason:
        "The vendor does not publish a SHA-256 for this release, so Mattrax cannot pin the bytes it downloads.",
    };

  if (!release.signingTeamId)
    return {
      status: "not-installable",
      label: "No signing identity",
      reason:
        "No expected Developer ID team is published for this app, so the package's signing identity cannot be checked against a vendor record.",
    };

  if (!release.downloadUrl.startsWith("https://"))
    return {
      status: "not-installable",
      label: "Insecure URL",
      reason: "The download URL is not HTTPS.",
    };

  if (options.missing || options.expired)
    return {
      status: "not-installable",
      label: "Stale",
      reason:
        "This release is no longer in the current feed. It is retained for audit, but a new install must use a current release.",
    };

  if (options.stale)
    return {
      status: "not-installable",
      label: "Feed stale",
      reason:
        "The release feed has not refreshed recently. The known hash is kept, but a new install waits for a successful refresh.",
    };

  if (!release.bundleId)
    return {
      status: "not-installable",
      label: "No bundle id",
      reason: "The catalogue mapping is missing a bundle identifier for this release.",
    };

  return { status: "ready", label: "Hash-pinned PKG" };
};

const DAY_MS = 24 * 60 * 60 * 1_000;

export const releaseAgeDays = (value: string | Date | null | undefined, now: Date): number | null => {
  if (!value) return null;

  const time = value instanceof Date ? value.getTime() : Date.parse(value);

  if (!Number.isFinite(time)) return null;

  return Math.max(0, (now.getTime() - time) / DAY_MS);
};

export const catalogueReleaseIsStale = (
  lastSeenAt: string | Date | null | undefined,
  now: Date,
  staleAfterDays = DEFAULT_RELEASE_STALE_AFTER_DAYS,
): boolean => {
  const age = releaseAgeDays(lastSeenAt, now);

  return age === null || age > staleAfterDays;
};

export const catalogueReleaseIsExpired = (
  lastSeenAt: string | Date | null | undefined,
  now: Date,
  expiredAfterDays = DEFAULT_RELEASE_EXPIRED_AFTER_DAYS,
): boolean => {
  const age = releaseAgeDays(lastSeenAt, now);

  return age === null || age > expiredAfterDays;
};
