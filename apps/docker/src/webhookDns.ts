import { Resolver } from "node:dns/promises";
import { Effect } from "effect";
import { WebhookAddressLookupError } from "@mattrax/mdm-core";
import type { WebhookAddressLookup, WebhookDnsRecord } from "@mattrax/mdm-core";

/**
 * Node's resolver does not expose a TTL for CNAME records through
 * `resolveCname`. A short, conservative TTL keeps a rewritten alias from being
 * pinned for longer than its owner intended while still avoiding a lookup per
 * delivery.
 */
const CNAME_TTL_SECONDS = 30;

const errorCode = (cause: unknown): string | undefined =>
  typeof cause === "object" && cause !== null && "code" in cause
    ? String((cause as { readonly code?: unknown }).code ?? "") || undefined
    : undefined;

/**
 * DNS lookup for a Node self-host. Uses the host's configured resolver, which
 * matters for split-horizon DNS and for deployments that block public DoH.
 * `ENOTFOUND`/`ENODATA` are "no records" rather than a resolver failure, so a
 * hostname that only has an AAAA record still works.
 */
export const nodeWebhookAddressLookup = (
  options: {
    readonly timeoutMs?: number;
    readonly tries?: number;
    /** Test seam; production constructs a resolver with the options above. */
    readonly resolver?: Resolver;
  } = {},
): WebhookAddressLookup => {
  const timeout = options.timeoutMs ?? 3_000;
  const tries = options.tries ?? 2;

  return (hostname) =>
    Effect.tryPromise({
      try: async () => {
        const resolver = options.resolver ?? new Resolver({ timeout, tries });
        const records: WebhookDnsRecord[] = [];

        const optional = async <A>(lookup: () => Promise<A>): Promise<A | undefined> => {
          try {
            return await lookup();
          } catch (error) {
            const code = errorCode(error);

            if (code === "ENOTFOUND" || code === "ENODATA") return undefined;

            throw error;
          }
        };

        const [ipv4, ipv6, aliases] = await Promise.all([
          optional(() => resolver.resolve4(hostname, { ttl: true })),
          optional(() => resolver.resolve6(hostname, { ttl: true })),
          optional(() => resolver.resolveCname(hostname)),
        ]);

        for (const record of ipv4 ?? [])
          records.push({
            type: "A",
            value: record.address,
            ttlSeconds: Math.max(0, Math.floor(record.ttl ?? 0)),
          });

        for (const record of ipv6 ?? [])
          records.push({
            type: "AAAA",
            value: record.address,
            ttlSeconds: Math.max(0, Math.floor(record.ttl ?? 0)),
          });

        for (const alias of aliases ?? [])
          records.push({
            type: "CNAME",
            value: alias,
            ttlSeconds: CNAME_TTL_SECONDS,
          });

        return records;
      },
      catch: (cause) =>
        new WebhookAddressLookupError({
          message: `DNS lookup failed${errorCode(cause) ? ` (${errorCode(cause)})` : ""}`,
        }),
    });
};
