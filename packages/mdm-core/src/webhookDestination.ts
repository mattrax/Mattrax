import { Context, Data, Effect, Option, Result, Schema } from "effect";
import { HttpClient, HttpClientRequest } from "effect/http";
import {
  isWebhookIpLiteral,
  webhookAddressProblem,
  webhookResolvedAddressProblem,
  webhookUrlProblem,
} from "@mattrax/enterprise-domain";

/**
 * Resolved-address policy for customer webhooks.
 *
 * The syntax guard in `@mattrax/enterprise-domain` cannot see DNS answers, so
 * a dotted hostname that resolves to loopback, a private network, CGNAT or a
 * link-local metadata service would otherwise be accepted. This module resolves
 * the hostname first, follows CNAME chains, rejects every answer that is not a
 * public address and caches the result for the record's own TTL.
 *
 * Residual risk: the resolve happens just before the delivery, but the HTTP
 * client resolves the name again when it connects. A hostile authoritative DNS
 * server can answer public to this check and private to the runtime (DNS
 * rebinding / TOCTOU). Neither supported runtime exposes a resolution hook we
 * could use to pin the connection to the checked address, so platform egress
 * policy remains the second control. See `docs/reference/threat-model.md`.
 */

export type WebhookDnsRecord = {
  readonly type: "A" | "AAAA" | "CNAME";
  readonly value: string;
  readonly ttlSeconds: number;
};

export class WebhookAddressLookupError extends Data.TaggedError("WebhookAddressLookupError")<{
  readonly message: string;
}> {}

/**
 * Low-level DNS answer lookup. A host returns the records the resolver saw,
 * including CNAME hops that were not followed automatically. Injected so a
 * host can use its platform resolver (Node `dns`) and tests stay hermetic.
 */
export type WebhookAddressLookup = (
  hostname: string,
) => Effect.Effect<
  ReadonlyArray<WebhookDnsRecord>,
  WebhookAddressLookupError,
  HttpClient.HttpClient
>;

export type WebhookDestinationCheck =
  | { readonly ok: true }
  | {
      readonly ok: false;
      readonly message: string;
      /** True for a transient resolver failure; a private answer is permanent. */
      readonly retryable: boolean;
    };

export type WebhookDestinationPolicyService = {
  check: (url: string) => Effect.Effect<WebhookDestinationCheck, never, HttpClient.HttpClient>;
};

const MAX_CNAME_DEPTH = 8;

/** A DNS TTL can be long; re-checking more often bounds a rebinding window. */
const DEFAULT_MAX_TTL_MS = 60_000;

/** A failed lookup is cached only briefly so a fixed record recovers quickly. */
const DEFAULT_NEGATIVE_TTL_MS = 5_000;

const DEFAULT_CACHE_ENTRIES = 512;

/** Nodes resolve through the platform; the Worker has no resolver API, so use DoH. */
export const WEBHOOK_DOH_ENDPOINT = "https://cloudflare-dns.com/dns-query";

const DOH_TIMEOUT_MS = 3_000;
const DOH_MAX_BODY_BYTES = 64 * 1024;

type CacheEntry =
  | {
      readonly kind: "records";
      readonly records: ReadonlyArray<WebhookDnsRecord>;
      readonly expiresAt: number;
    }
  | { readonly kind: "failed"; readonly message: string; readonly expiresAt: number };

/**
 * Bounded, TTL-respecting cache of resolved answers. Expired entries are
 * removed on read; the oldest entry is evicted when the cap is reached. A TTL
 * of zero is never cached, matching DNS semantics.
 */
export class WebhookDestinationCache {
  readonly #entries = new Map<string, CacheEntry>();

  constructor(readonly maxEntries = DEFAULT_CACHE_ENTRIES) {}

  get(hostname: string, now: number): CacheEntry | undefined {
    const entry = this.#entries.get(hostname);

    if (!entry) return undefined;

    if (entry.expiresAt <= now) {
      this.#entries.delete(hostname);

      return undefined;
    }

    // Refresh insertion order so the least recently used entry is evicted.
    this.#entries.delete(hostname);
    this.#entries.set(hostname, entry);

    return entry;
  }

  set(hostname: string, entry: CacheEntry, now: number): void {
    const ttl = entry.expiresAt - now;

    if (ttl <= 0) return;

    this.#entries.delete(hostname);

    if (this.#entries.size >= this.maxEntries) {
      const oldest = this.#entries.keys().next().value;

      if (oldest !== undefined) this.#entries.delete(oldest);
    }

    this.#entries.set(hostname, entry);
  }

  clear(): void {
    this.#entries.clear();
  }

  get size(): number {
    return this.#entries.size;
  }
}

const normalizeHost = (hostname: string): string => hostname.trim().toLowerCase().replace(/\.$/, "");

const cnameTarget = (value: string): string => normalizeHost(value);

/**
 * Follow CNAME hops until an A/AAAA answer is found. The TTL of a chain is the
 * minimum TTL of every record in it, so a short-lived CNAME cannot be hidden
 * behind a long-lived address record.
 */
const resolveChain = (
  lookup: WebhookAddressLookup,
  hostname: string,
): Effect.Effect<
  { readonly records: ReadonlyArray<WebhookDnsRecord>; readonly ttlSeconds: number },
  WebhookAddressLookupError,
  HttpClient.HttpClient
> =>
  Effect.gen(function* () {
    const seen = new Set<string>();
    const collected: WebhookDnsRecord[] = [];
    let current = normalizeHost(hostname);
    let ttlSeconds = Number.POSITIVE_INFINITY;

    for (let depth = 0; depth <= MAX_CNAME_DEPTH; depth += 1) {
      if (!current || seen.has(current))
        return yield* Effect.fail(
          new WebhookAddressLookupError({ message: "Webhook hostname has a CNAME loop" }),
        );

      seen.add(current);

      const records = yield* lookup(current);

      for (const record of records) {
        if (!Number.isFinite(record.ttlSeconds) || record.ttlSeconds < 0) continue;

        collected.push(record);
        ttlSeconds = Math.min(ttlSeconds, record.ttlSeconds);
      }

      const addresses = records.filter((record) => record.type === "A" || record.type === "AAAA");

      if (addresses.length > 0)
        return {
          records: collected.filter((record) => record.type === "A" || record.type === "AAAA"),
          ttlSeconds: ttlSeconds === Number.POSITIVE_INFINITY ? 0 : ttlSeconds,
        };

      const cname = records.find((record) => record.type === "CNAME");

      if (!cname)
        return {
          records: [],
          ttlSeconds: ttlSeconds === Number.POSITIVE_INFINITY ? 0 : ttlSeconds,
        };

      const target = cnameTarget(cname.value);

      // A CNAME target is a DNS name, never a URL or an address with a port.
      if (!target || target.length > 253 || /[\s/:?#@\\]/.test(target))
        return yield* Effect.fail(
          new WebhookAddressLookupError({ message: "Webhook hostname has an invalid CNAME target" }),
        );

      current = target;
    }

    return yield* Effect.fail(
      new WebhookAddressLookupError({ message: "Webhook hostname has too many CNAME hops" }),
    );
  });

const checkRecords = (records: ReadonlyArray<WebhookDnsRecord>): WebhookDestinationCheck => {
  const addresses = records.flatMap((record) =>
    record.type === "A" || record.type === "AAAA" ? [record.value] : [],
  );
  const problem = webhookResolvedAddressProblem(addresses);

  return problem
    ? { ok: false, message: problem, retryable: false }
    : { ok: true };
};

export type WebhookDestinationPolicyOptions = {
  /** Override the resolver. The default uses DNS-over-HTTPS on Workers. */
  readonly lookup?: WebhookAddressLookup;
  readonly cache?: WebhookDestinationCache;
  /** Injectable clock, in epoch milliseconds. */
  readonly now?: () => number;
  /** Never trust a DNS TTL longer than this. */
  readonly maxTtlMs?: number;
  /** How long an unresolvable hostname is remembered. */
  readonly negativeTtlMs?: number;
};

const failed = (message: string, retryable: boolean): WebhookDestinationCheck => ({
  ok: false,
  message,
  retryable,
});

export const makeWebhookDestinationPolicy = (
  options: WebhookDestinationPolicyOptions = {},
): WebhookDestinationPolicyService => {
  const lookup = options.lookup ?? makeDohWebhookAddressLookup();
  const cache = options.cache ?? new WebhookDestinationCache();
  const now = options.now ?? Date.now;
  const maxTtlMs = options.maxTtlMs ?? DEFAULT_MAX_TTL_MS;
  const negativeTtlMs = options.negativeTtlMs ?? DEFAULT_NEGATIVE_TTL_MS;

  return {
    check: (input) =>
      Effect.gen(function* () {
        const syntaxProblem = webhookUrlProblem(input);

        if (syntaxProblem) return failed(syntaxProblem, false);
        const url = new URL(input.trim());
        const hostname = normalizeHost(url.hostname);

        if (!hostname) return failed("Enter a valid URL", false);

        // The URL parser has already normalised decimal/octal/hex IPv4 forms
        // and bracketed IPv6, so a literal is classified synchronously.
        if (isWebhookIpLiteral(hostname)) {
          const problem = webhookAddressProblem(hostname);

          return problem ? failed(problem, false) : { ok: true };
        }

        const checkedAt = now();
        const cached = cache.get(hostname, checkedAt);

        if (cached)
          return cached.kind === "failed"
            ? failed(cached.message, false)
            : checkRecords(cached.records);

        const resolved = yield* resolveChain(lookup, hostname).pipe(Effect.result);

        if (Result.isFailure(resolved)) {
          // A resolver failure is transient; deliver is retried by the caller.
          // It is deliberately not cached: a network blip must not pin the
          // hostname to "unresolvable" for its negative TTL.
          return failed("Webhook URL hostname could not be resolved", true);
        }

        const { records, ttlSeconds } = resolved.success;
        const ttlMs =
          ttlSeconds === 0 ? 0 : Math.min(Math.max(0, ttlSeconds * 1_000), maxTtlMs);
        const check = checkRecords(records);

        if (ttlMs > 0) {
          if (check.ok) cache.set(hostname, { kind: "records", records, expiresAt: checkedAt + ttlMs }, checkedAt);
          else
            cache.set(
              hostname,
              { kind: "failed", message: check.message, expiresAt: checkedAt + ttlMs },
              checkedAt,
            );
        } else if (records.length === 0 && negativeTtlMs > 0) {
          cache.set(
            hostname,
            {
              kind: "failed",
              message: "Webhook URL hostname did not resolve to an address",
              expiresAt: checkedAt + negativeTtlMs,
            },
            checkedAt,
          );
        }

        return check;
      }),
  };
};

const DohAnswer = Schema.Struct({
  Status: Schema.Number,
  Answer: Schema.optional(
    Schema.Array(
      Schema.Struct({
        type: Schema.Number,
        TTL: Schema.optional(Schema.Number),
        data: Schema.String,
      }),
    ),
  ),
});

const dohRecordType = (type: number): WebhookDnsRecord["type"] | undefined => {
  if (type === 1) return "A";
  if (type === 28) return "AAAA";
  if (type === 5) return "CNAME";

  return undefined;
};

/**
 * DNS-over-HTTPS lookup (Cloudflare JSON API). Works on Cloudflare Workers,
 * which have no resolver API, and on Node in environments where a host did not
 * inject its own resolver. Queries A and AAAA in parallel and keeps CNAME
 * records so the caller can follow the chain.
 */
export const makeDohWebhookAddressLookup = (
  options: {
    readonly endpoint?: string;
    readonly timeoutMs?: number;
  } = {},
): WebhookAddressLookup => {
  const endpoint = options.endpoint ?? WEBHOOK_DOH_ENDPOINT;
  const timeoutMs = options.timeoutMs ?? DOH_TIMEOUT_MS;

  return (hostname) =>
    Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;
      const query = (type: "A" | "AAAA", name: string) =>
        Effect.gen(function* () {
          const url = new URL(endpoint);
          url.searchParams.set("name", name);
          url.searchParams.set("type", type);

          const response = yield* client.execute(
            HttpClientRequest.get(url.toString()).pipe(
              // Cloudflare's DoH JSON endpoint rejects `Accept: application/json`
              // with HTTP 400; this media type is the protocol requirement.
              HttpClientRequest.setHeader("accept", "application/dns-json"),
            ),
          );

          if (response.status < 200 || response.status >= 300)
            return yield* Effect.fail(
              new WebhookAddressLookupError({
                message: `DNS resolver returned HTTP ${response.status}`,
              }),
            );

          const text = yield* response.text;

          if (text.length > DOH_MAX_BODY_BYTES)
            return yield* Effect.fail(
              new WebhookAddressLookupError({ message: "DNS resolver response was too large" }),
            );

          let json: unknown;

          try {
            json = JSON.parse(text);
          } catch {
            return yield* Effect.fail(
              new WebhookAddressLookupError({ message: "DNS resolver returned invalid JSON" }),
            );
          }

          const decoded = Schema.decodeUnknownOption(DohAnswer)(json);

          if (Option.isNone(decoded))
            return yield* Effect.fail(
              new WebhookAddressLookupError({ message: "DNS resolver returned an invalid answer" }),
            );

          if (decoded.value.Status !== 0)
            return yield* Effect.fail(
              new WebhookAddressLookupError({
                message: `DNS resolver returned status ${decoded.value.Status}`,
              }),
            );

          const records: WebhookDnsRecord[] = [];

          for (const answer of decoded.value.Answer ?? []) {
            const recordType = dohRecordType(answer.type);

            if (!recordType) continue;
            const ttlSeconds =
              typeof answer.TTL === "number" && Number.isFinite(answer.TTL)
                ? Math.max(0, Math.floor(answer.TTL))
                : 0;
            const value = recordType === "CNAME" ? cnameTarget(answer.data) : answer.data.trim();

            if (!value) continue;
            records.push({ type: recordType, value, ttlSeconds });
          }

          return records;
        }).pipe(
          Effect.mapError((cause) =>
            cause instanceof WebhookAddressLookupError
              ? cause
              : new WebhookAddressLookupError({ message: "DNS lookup failed" }),
          ),
          Effect.timeoutOrElse({
            duration: timeoutMs,
            orElse: () =>
              Effect.fail(
                new WebhookAddressLookupError({ message: "DNS lookup timed out" }),
              ),
          }),
        );

      const answers = yield* Effect.all([query("A", hostname), query("AAAA", hostname)], {
        concurrency: 2,
      });

      return answers.flat();
    });
};

/**
 * Process-wide cache used by the default policy and by hosts that assemble the
 * service graph more than once. The Worker isolate and the Node process both
 * keep it for their lifetime; it is bounded by entry count and every entry
 * expires.
 */
export const defaultWebhookDestinationCache = new WebhookDestinationCache();

/**
 * Process-wide policy used when no host injects one. A host that has its own
 * cache or resolver builds one with `makeWebhookDestinationPolicy` instead.
 */
export const defaultWebhookDestinationPolicy = makeWebhookDestinationPolicy({
  cache: defaultWebhookDestinationCache,
});

/**
 * Resolved-address policy for outbound webhooks. The default is the DoH policy
 * above; a host that has a platform resolver (Node self-host) should inject
 * its own lookup through `makeWebhookDestinationPolicy`.
 */
export const WebhookDestinationPolicy = Context.Reference<WebhookDestinationPolicyService>(
  "@mattrax/mdm-core/WebhookDestinationPolicy",
  { defaultValue: () => defaultWebhookDestinationPolicy },
);
