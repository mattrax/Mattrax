import { Effect } from "effect";
import { R2, R2_PRIVATE_CACHE_CONTROL, toR2Error } from "@mattrax/enterprise-core";
import type { R2Error } from "@mattrax/enterprise-core";

/**
 * Chunked JSON artifacts.
 *
 * A tenant export/backup can be larger than one cheap in-memory string once the
 * job also has to survive a crash. The writer appends bounded chunks as
 * separate R2 objects and finishes with a manifest; the reader concatenates
 * them for a download or a restore. The manifest is the only key a caller has
 * to remember, so a legacy single-object backup keeps working unchanged.
 */
export const ARTIFACT_FORMAT = "mattrax.chunked-json";

export const ARTIFACT_MANIFEST_FILE = "manifest.json";

export type ArtifactManifest = {
  readonly format: typeof ARTIFACT_FORMAT;
  readonly version: 1;
  /** Part object keys in write order. */
  readonly parts: ReadonlyArray<string>;
  readonly bytes: number;
  readonly contentType: string;
  readonly filename: string;
};

export type ArtifactRead = {
  readonly text: string;
  /** Present for a chunked artifact; absent for a legacy single object. */
  readonly manifest: ArtifactManifest | null;
};

/** Prefix shared by a job's parts and its manifest. */
export const artifactPrefix = (organizationId: string, jobId: string): string =>
  `jobs/${organizationId}/${jobId}`;

export const artifactPartKey = (prefix: string, index: number): string =>
  `${prefix}/part-${String(index).padStart(6, "0")}.json`;

export const artifactManifestKey = (prefix: string): string => `${prefix}/${ARTIFACT_MANIFEST_FILE}`;

export const parseArtifactManifest = (text: string): ArtifactManifest | null => {
  if (!text.startsWith("{")) return null;

  try {
    const value: unknown = JSON.parse(text);

    if (
      value === null ||
      typeof value !== "object" ||
      (value as { format?: unknown }).format !== ARTIFACT_FORMAT
    )
      return null;

    const manifest = value as Partial<ArtifactManifest>;

    if (
      manifest.version !== 1 ||
      !Array.isArray(manifest.parts) ||
      !manifest.parts.every((part) => typeof part === "string") ||
      typeof manifest.bytes !== "number" ||
      typeof manifest.contentType !== "string" ||
      typeof manifest.filename !== "string"
    )
      return null;

    return manifest as ArtifactManifest;
  } catch {
    return null;
  }
};

/** Write one bounded chunk. Parts are idempotent on key, so a retry overwrites. */
export const putArtifactPart = (
  r2: R2["Service"],
  key: string,
  body: string,
): Effect.Effect<void, R2Error> =>
  r2
    .put(key, body, {
      httpMetadata: {
        contentType: "application/json; charset=utf-8",
        cacheControl: R2_PRIVATE_CACHE_CONTROL,
      },
    })
    .pipe(Effect.asVoid);

/** Finish an artifact by writing the manifest its readers use. */
export const putArtifactManifest = (
  r2: R2["Service"],
  key: string,
  manifest: ArtifactManifest,
): Effect.Effect<void, R2Error> =>
  r2
    .put(key, JSON.stringify(manifest), {
      httpMetadata: {
        contentType: "application/json; charset=utf-8",
        cacheControl: R2_PRIVATE_CACHE_CONTROL,
      },
      customMetadata: { format: ARTIFACT_FORMAT, parts: String(manifest.parts.length) },
    })
    .pipe(Effect.asVoid);

/**
 * Read a chunked artifact, or return a legacy object as-is. A part that has
 * gone missing is an error rather than a truncated bundle, so a download never
 * silently succeeds with half a tenant.
 */
export const readArtifact = (
  r2: R2["Service"],
  key: string,
): Effect.Effect<ArtifactRead, R2Error> =>
  Effect.gen(function* () {
    const object = yield* r2.get(key);
    const text = yield* Effect.tryPromise({
      try: () => object.text(),
      catch: toR2Error,
    });

    const manifest = parseArtifactManifest(text);

    if (!manifest) return { text, manifest: null };

    const parts: string[] = [];

    for (const partKey of manifest.parts) {
      const part = yield* r2.get(partKey);
      parts.push(
        yield* Effect.tryPromise({
          try: () => part.text(),
          catch: toR2Error,
        }),
      );
    }

    return { text: parts.join(""), manifest };
  });

/** Remove a manifest and every part it references. */
export const deleteArtifact = (
  r2: R2["Service"],
  key: string,
): Effect.Effect<void, R2Error> =>
  Effect.gen(function* () {
    const object = yield* r2.get(key).pipe(
      Effect.map((value) => value),
      // A missing object has nothing to clean up.
      Effect.catchTag("R2FileNotFound", () => Effect.succeed(null)),
    );

    if (!object) return;

    const text = yield* Effect.tryPromise({
      try: () => object.text(),
      catch: toR2Error,
    });
    const manifest = parseArtifactManifest(text);

    yield* r2.delete(key);

    if (manifest && manifest.parts.length > 0) yield* r2.delete(manifest.parts);
  });
