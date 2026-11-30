import { Option, Schema } from "effect";

/**
 * Self-hosted version checks.
 *
 * The canonical "latest server release" pointer is the `latest.json` asset on
 * the rolling `server-channels` GitHub release, published by `release.yml`
 * for stable tags only (the agent uses its own `agent-channels` release).
 * A deployment fetches it at most once an hour. A failed fetch is a soft
 * "could not check": the last successful answer stays visible as stale rather
 * than turning the About page into an error.
 */

export const RELEASE_MANIFEST_URL =
  "https://github.com/mattrax/Mattrax/releases/download/server-channels/latest.json";

/** One hour. The POST check bypasses this for an explicit "check now". */
export const DEPLOYMENT_UPDATE_CACHE_MS = 60 * 60 * 1_000;

/** After a failed upstream fetch, wait before trying again on a plain GET. */
export const DEPLOYMENT_UPDATE_RETRY_MS = 5 * 60 * 1_000;

/** A release-manifest request must never hold the About page open. */
export const DEPLOYMENT_UPDATE_TIMEOUT_MS = 5_000;

/** Strict SemVer 2.0, with the release tag's optional leading `v`. */
const versionPattern =
  /^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

const releaseUrl = Schema.String.check(
  Schema.makeFilter<string>((value) => {
    try {
      const url = new URL(value);

      return url.protocol === "https:" || url.protocol === "http:"
        ? true
        : "an http: or https: URL";
    } catch {
      return "a valid URL";
    }
  }),
);

export const ReleaseManifest = Schema.Struct({
  version: Schema.String.check(Schema.makeFilter<string>((value) => versionPattern.test(value))),
  releasedAt: Schema.String,
  notesUrl: releaseUrl,
  image: Schema.String,
});

export type ReleaseManifest = Schema.Schema.Type<typeof ReleaseManifest>;

export const DeploymentUpdateResult = Schema.Struct({
  current: Schema.String,
  latest: Schema.NullOr(Schema.String),
  updateAvailable: Schema.NullOr(Schema.Boolean),
  checkedAt: Schema.NullOr(Schema.String),
  stale: Schema.Boolean,
  notesUrl: Schema.NullOr(Schema.String),
  releasedAt: Schema.NullOr(Schema.String),
  image: Schema.NullOr(Schema.String),
});

export type DeploymentUpdateResult = Schema.Schema.Type<typeof DeploymentUpdateResult>;

export type SemanticVersion = {
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
  readonly prerelease: ReadonlyArray<string>;
};

/** Parse the release version grammar Docker tags allow, with or without a `v`. */
export const parseSemanticVersion = (input: string): SemanticVersion | undefined => {
  const match = versionPattern.exec(input.trim());

  if (!match) return undefined;

  const [, major, minor, patch, prerelease] = match;

  if (major === undefined || minor === undefined || patch === undefined) return undefined;

  return {
    major: Number(major),
    minor: Number(minor),
    patch: Number(patch),
    prerelease: prerelease ? prerelease.split(".") : [],
  };
};

const comparePrerelease = (left: ReadonlyArray<string>, right: ReadonlyArray<string>): number => {
  // A release outranks any prerelease of the same major/minor/patch.
  if (left.length === 0 && right.length === 0) return 0;
  if (left.length === 0) return 1;
  if (right.length === 0) return -1;

  const length = Math.max(left.length, right.length);

  for (let index = 0; index < length; index += 1) {
    const a = left[index];
    const b = right[index];

    if (a === undefined) return -1;
    if (b === undefined) return 1;
    if (a === b) continue;

    const numericA = /^\d+$/.test(a);
    const numericB = /^\d+$/.test(b);

    if (numericA && numericB) {
      // Compare by digit count then lexically; `Number` loses precision for
      // long identifiers. The strict parser already rejected leading zeros.
      if (a.length !== b.length) return a.length < b.length ? -1 : 1;
      if (a !== b) return a < b ? -1 : 1;
      continue;
    }

    // Numeric identifiers always have lower precedence than alphanumeric ones.
    if (numericA) return -1;
    if (numericB) return 1;

    return a < b ? -1 : 1;
  }

  return 0;
};

/** SemVer 2.0 precedence: negative, zero or positive, ignoring build metadata. */
export const compareSemanticVersions = (left: string, right: string): number | undefined => {
  const a = parseSemanticVersion(left);
  const b = parseSemanticVersion(right);

  if (!a || !b) return undefined;

  if (a.major !== b.major) return a.major < b.major ? -1 : 1;
  if (a.minor !== b.minor) return a.minor < b.minor ? -1 : 1;
  if (a.patch !== b.patch) return a.patch < b.patch ? -1 : 1;

  return comparePrerelease(a.prerelease, b.prerelease);
};

/** True only when `latest` is a strictly newer release than `current`. */
export const isUpdateAvailable = (current: string, latest: string): boolean | null => {
  const comparison = compareSemanticVersions(latest, current);

  return comparison === undefined ? null : comparison > 0;
};

const normaliseVersion = (value: string): string => value.replace(/^v/i, "").trim();

export type DeploymentUpdateFetch = (input: string, init?: RequestInit) => Promise<Response>;

export type DeploymentUpdateServiceOptions = {
  /** The version this deployment is running. */
  readonly current: () => string;
  readonly fetchImpl?: DeploymentUpdateFetch;
  readonly now?: () => number;
  readonly ttlMs?: number;
  readonly retryMs?: number;
  readonly timeoutMs?: number;
  readonly manifestUrl?: string;
  /** Read-only token for a private mirror or a higher GitHub rate limit. */
  readonly token?: string;
};

export type DeploymentUpdateService = {
  readonly check: (options?: { readonly force?: boolean }) => Promise<DeploymentUpdateResult>;
};

type CachedUpdate = {
  readonly result: DeploymentUpdateResult;
  readonly fetchedAt: number;
};

type FailedUpdate = {
  readonly result: DeploymentUpdateResult;
  readonly failedAt: number;
};

/**
 * Build the isolate-local cache. Tests supply `fetchImpl` and `now`; the API
 * creates one service at module scope so warm isolates share the answer.
 */
export const createDeploymentUpdateService = (
  options: DeploymentUpdateServiceOptions,
): DeploymentUpdateService => {
  const fetchImpl: DeploymentUpdateFetch = options.fetchImpl ?? fetch;
  const now = options.now ?? Date.now;
  const ttlMs = options.ttlMs ?? DEPLOYMENT_UPDATE_CACHE_MS;
  const retryMs = options.retryMs ?? DEPLOYMENT_UPDATE_RETRY_MS;
  const timeoutMs = options.timeoutMs ?? DEPLOYMENT_UPDATE_TIMEOUT_MS;
  const manifestUrl = options.manifestUrl ?? RELEASE_MANIFEST_URL;

  let cached: CachedUpdate | undefined;
  let failed: FailedUpdate | undefined;
  let inFlight: Promise<DeploymentUpdateResult> | undefined;

  const fetchManifest = async (): Promise<ReleaseManifest> => {
    const headers = new Headers({
      accept: "application/json",
      "user-agent": `Mattrax-Server/${options.current()}`,
    });

    if (options.token) headers.set("authorization", `Bearer ${options.token}`);

    const response = await fetchImpl(manifestUrl, {
      headers,
      // Air-gapped installations and a stalled GitHub must resolve to the soft
      // "could not check" state instead of holding the settings request open.
      signal: AbortSignal.timeout(timeoutMs),
    });

    if (!response.ok) throw new Error(`The release manifest is unavailable (${response.status}).`);

    const decoded = Option.getOrUndefined(
      Schema.decodeUnknownOption(ReleaseManifest)(await response.json()),
    );

    if (!decoded) throw new Error("The release manifest has an unexpected shape.");

    return decoded;
  };

  const resultFor = (
    manifest: ReleaseManifest,
    checkedAtMs: number,
    stale: boolean,
  ): DeploymentUpdateResult => {
    const current = options.current();
    const latest = normaliseVersion(manifest.version);

    return {
      current,
      latest,
      updateAvailable: isUpdateAvailable(current, latest),
      checkedAt: new Date(checkedAtMs).toISOString(),
      stale,
      notesUrl: manifest.notesUrl,
      releasedAt: manifest.releasedAt,
      image: manifest.image,
    };
  };

  const unavailable = (): DeploymentUpdateResult => ({
    current: options.current(),
    latest: null,
    updateAvailable: null,
    checkedAt: null,
    stale: true,
    notesUrl: null,
    releasedAt: null,
    image: null,
  });

  return {
    async check(checkOptions = {}) {
      const force = checkOptions.force === true;
      const at = now();

      if (!force) {
        if (cached && at - cached.fetchedAt < ttlMs) return cached.result;
        if (failed && at - failed.failedAt < retryMs) return failed.result;
      }

      // Concurrent About pages and a user pressing "Check" share one upstream
      // request instead of each opening their own.
      if (inFlight) return inFlight;

      const request = (async (): Promise<DeploymentUpdateResult> => {
        try {
          const manifest = await fetchManifest();
          const result = resultFor(manifest, at, false);

          cached = { result, fetchedAt: at };
          failed = undefined;

          return result;
        } catch {
          // A fresh install with no previous answer still has to render softly;
          // a deployment that has checked before keeps showing that answer.
          const result = cached ? { ...cached.result, stale: true } : unavailable();

          failed = { result, failedAt: at };

          return result;
        }
      })();

      const tracked = request.finally(() => {
        if (inFlight === tracked) inFlight = undefined;
      });
      inFlight = tracked;

      return tracked;
    },
  };
};
