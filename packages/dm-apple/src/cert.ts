import { Data, Effect, Exit } from "effect";
import { parseCertificateMetadata } from "@mattrax/apns";

/** Injectable parser seam; production uses the shared APNs parser. */
export type ParseCertificateMetadata = typeof parseCertificateMetadata;

/** The configured certificate could not be parsed. */
export class AppleTopicError extends Data.TaggedError("AppleTopicError")<{
  readonly cause: unknown;
}> {}

type TopicCacheEntry = {
  /** One memoized parse; a failed exit expires immediately. */
  readonly load: Effect.Effect<string | null, AppleTopicError>;
};

/**
 * Parsed topics are keyed by the certificate PEM itself. A rotated certificate
 * is a different key, so rotation takes effect immediately without a TTL, while
 * repeated runtimes in the same isolate reuse one PKIjs parse/import.
 */
const topicCache = new Map<string, TopicCacheEntry>();
const MAX_CACHED_CERTIFICATES = 8;

/** Test hook: drop parsed topics so tests observe a fresh parse. */
export const resetAppleTopicCache = (): void => {
  topicCache.clear();
};

const parseTopic = (
  pem: string,
  parse: ParseCertificateMetadata,
): Effect.Effect<string | null, AppleTopicError> =>
  Effect.tryPromise({
    try: () => parse(pem),
    catch: (cause) => new AppleTopicError({ cause }),
  }).pipe(Effect.map((metadata) => metadata.topic ?? metadata.commonName ?? null));

/**
 * Read the APNs topic from the same X.509 parser used by certificate uploads.
 * Apple MDM vendor certificates normally carry the topic in UID; older
 * certificates carry it in CN, so retain that compatibility fallback.
 *
 * The cache is module-wide (configuration scope), not service-instance scope:
 * the hosted Worker rebuilds its Effect graph per request. Concurrent callers
 * share one parse and interruption only abandons it once every caller has left.
 * A failed parse is a typed failure cached with a zero TTL, so a transient
 * failure is retried instead of returning `null` for the rest of the isolate.
 */
export const extractTopicFromCertPemEffect = (
  pem: string,
  parse: ParseCertificateMetadata = parseCertificateMetadata,
): Effect.Effect<string | null, AppleTopicError> => {
  const key = pem.trim();
  const cached = topicCache.get(key);

  if (cached) {
    // Refresh insertion order so eviction drops the least-recently used PEM.
    topicCache.delete(key);
    topicCache.set(key, cached);

    return cached.load;
  }

  const entry: TopicCacheEntry = {
    load: Effect.runSync(
      Effect.cachedWithTTL(parseTopic(pem, parse), (exit) =>
        Exit.isSuccess(exit) ? "Infinity" : 0,
      ),
    ),
  };

  topicCache.set(key, entry);

  while (topicCache.size > MAX_CACHED_CERTIFICATES) {
    const oldest = topicCache.keys().next().value;

    if (oldest === undefined) break;
    topicCache.delete(oldest);
  }

  return entry.load;
};

/**
 * Promise adapter for callers that are not already in Effect. Unreadable
 * certificates still resolve to `null`, matching the previous contract; the
 * failure itself is not cached, so the next call re-parses.
 */
export function extractTopicFromCertPem(
  pem: string,
  parse: ParseCertificateMetadata = parseCertificateMetadata,
): Promise<string | null> {
  return Effect.runPromise(
    extractTopicFromCertPemEffect(pem, parse).pipe(
      Effect.catchTag("AppleTopicError", () => Effect.succeed(null)),
    ),
  );
}
