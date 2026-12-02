import { Effect, Layer } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import {
  WebhookAddressLookupError,
  WebhookDestinationCache,
  makeDohWebhookAddressLookup,
  makeWebhookDestinationPolicy,
} from "./webhookDestination.js";
import type {
  WebhookAddressLookup,
  WebhookDnsRecord,
  WebhookDestinationCheck,
} from "./webhookDestination.js";
import { parseIpv6Hextets, webhookAddressProblem } from "@mattrax/enterprise-domain";

/** Fails if the destination check unexpectedly performs a network request. */
const noNetwork = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make(() => Effect.die(new Error("unexpected HTTP request in webhook DNS test"))),
);

const run = <A, E>(effect: Effect.Effect<A, E, HttpClient.HttpClient>) =>
  Effect.runPromise(effect.pipe(Effect.provide(noNetwork)) as Effect.Effect<A, E, never>);

const runWith = <A, E>(
  effect: Effect.Effect<A, E, HttpClient.HttpClient>,
  client: HttpClient.HttpClient,
) =>
  Effect.runPromise(
    effect.pipe(Effect.provideService(HttpClient.HttpClient, client)) as Effect.Effect<A, E, never>,
  );

const answer = (
  table: Record<string, ReadonlyArray<WebhookDnsRecord> | Error | undefined>,
) => {
  const calls: string[] = [];
  const lookup: WebhookAddressLookup = (hostname) => {
    calls.push(hostname);
    const value = table[hostname];

    if (value === undefined)
      return Effect.fail(new WebhookAddressLookupError({ message: "not found" }));

    if (value instanceof Error)
      return Effect.fail(new WebhookAddressLookupError({ message: value.message }));

    return Effect.succeed(value);
  };

  return { lookup, calls };
};

const publicAddress = (value = "93.184.216.34", ttlSeconds = 60): WebhookDnsRecord => ({
  type: "A",
  value,
  ttlSeconds,
});

const check = (policy: ReturnType<typeof makeWebhookDestinationPolicy>, url: string) =>
  run(policy.check(url)) as Promise<WebhookDestinationCheck>;

const expectBlocked = (result: WebhookDestinationCheck) => {
  expect(result.ok).toBe(false);

  if (!result.ok) expect(result.message).toMatch(/^Webhook URLs must not target/);
};

describe("webhook address classification", () => {
  it("parses every valid IPv6 spelling", () => {
    expect(parseIpv6Hextets("::")).toEqual([0, 0, 0, 0, 0, 0, 0, 0]);
    expect(parseIpv6Hextets("2001:db8::1")).toEqual([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1]);
    expect(parseIpv6Hextets("::FFFF:7F00:1")).toEqual([0, 0, 0, 0, 0, 0xffff, 0x7f00, 1]);
    expect(parseIpv6Hextets("::ffff:127.0.0.1")).toEqual([0, 0, 0, 0, 0, 0xffff, 0x7f00, 1]);
    expect(parseIpv6Hextets("1:2:3:4:5:6:7:8")).toHaveLength(8);
    expect(parseIpv6Hextets("1::2::3")).toBeNull();
    expect(parseIpv6Hextets("1:2:3:4:5:6:7:8:9")).toBeNull();
    expect(parseIpv6Hextets("gggg::1")).toBeNull();
    expect(parseIpv6Hextets("fe80::1%eth0")).toBeNull();
  });

  it("classifies IPv4-translated and documentation ranges", () => {
    expect(webhookAddressProblem("::ffff:0:127.0.0.1")).toBe(
      "Webhook URLs must not target a private address",
    );
    expect(webhookAddressProblem("::ffff:0:10.0.0.1")).toBe(
      "Webhook URLs must not target a private address",
    );
    expect(webhookAddressProblem("::ffff:0:8.8.8.8")).toBeNull();
    expect(webhookAddressProblem("2001:db8::1")).toBe(
      "Webhook URLs must not target a private address",
    );
  });
});

describe("webhook resolved-address policy", () => {
  it("accepts a hostname that resolves to a public address", async () => {
    const { lookup, calls } = answer({ "hooks.example.com": [publicAddress()] });
    const policy = makeWebhookDestinationPolicy({ lookup });

    await expect(check(policy, "https://hooks.example.com/mattrax")).resolves.toEqual({ ok: true });
    expect(calls).toEqual(["hooks.example.com"]);
  });

  it("rejects a private A answer", async () => {
    const { lookup } = answer({ "hooks.example.com": [publicAddress("10.0.0.5")] });
    const policy = makeWebhookDestinationPolicy({ lookup });

    expectBlocked(await check(policy, "https://hooks.example.com/mattrax"));
  });

  it("rejects a private AAAA answer", async () => {
    const { lookup } = answer({
      "hooks.example.com": [{ type: "AAAA", value: "fd00::1", ttlSeconds: 60 }],
    });
    const policy = makeWebhookDestinationPolicy({ lookup });

    expectBlocked(await check(policy, "https://hooks.example.com/mattrax"));
  });

  it("rejects a mixed public and private answer", async () => {
    const { lookup } = answer({
      "hooks.example.com": [publicAddress(), publicAddress("127.0.0.1")],
    });
    const policy = makeWebhookDestinationPolicy({ lookup });

    expectBlocked(await check(policy, "https://hooks.example.com/mattrax"));
  });

  it("follows a CNAME chain to a public address", async () => {
    const { lookup, calls } = answer({
      "hooks.example.com": [{ type: "CNAME", value: "edge.example.net.", ttlSeconds: 30 }],
      "edge.example.net": [publicAddress()],
    });
    const policy = makeWebhookDestinationPolicy({ lookup });

    await expect(check(policy, "https://hooks.example.com/mattrax")).resolves.toEqual({ ok: true });
    expect(calls).toEqual(["hooks.example.com", "edge.example.net"]);
  });

  it("rejects a CNAME chain that ends at a private address", async () => {
    const { lookup } = answer({
      "hooks.example.com": [{ type: "CNAME", value: "internal.example.net", ttlSeconds: 30 }],
      "internal.example.net": [publicAddress("169.254.169.254")],
    });
    const policy = makeWebhookDestinationPolicy({ lookup });

    expectBlocked(await check(policy, "https://hooks.example.com/mattrax"));
  });

  it("rejects a CNAME loop instead of spinning", async () => {
    const { lookup, calls } = answer({
      "a.example.com": [{ type: "CNAME", value: "b.example.com", ttlSeconds: 30 }],
      "b.example.com": [{ type: "CNAME", value: "a.example.com", ttlSeconds: 30 }],
    });
    const policy = makeWebhookDestinationPolicy({ lookup });

    const result = await check(policy, "https://a.example.com/hook");

    expect(result).toMatchObject({ ok: false, retryable: true });
    expect(calls.length).toBeLessThanOrEqual(3);
  });

  it("rejects a resolver failure and does not cache it", async () => {
    const { lookup, calls } = answer({ "hooks.example.com": new Error("SERVFAIL") });
    const policy = makeWebhookDestinationPolicy({ lookup });

    const first = await check(policy, "https://hooks.example.com/mattrax");

    expect(first).toMatchObject({
      ok: false,
      retryable: true,
      message: "Webhook URL hostname could not be resolved",
    });
    await check(policy, "https://hooks.example.com/mattrax");
    expect(calls).toHaveLength(2);
  });

  it("rejects a hostname with no address and caches the negative answer briefly", async () => {
    const { lookup, calls } = answer({ "empty.example.com": [] });
    const policy = makeWebhookDestinationPolicy({ lookup, negativeTtlMs: 5_000 });

    const first = await check(policy, "https://empty.example.com/hook");

    expect(first).toMatchObject({ ok: false, retryable: false });
    await check(policy, "https://empty.example.com/hook");
    expect(calls).toHaveLength(1);
  });

  it("never resolves IP literals", async () => {
    const lookup: WebhookAddressLookup = () =>
      Effect.die(new Error("IP literals must not reach the resolver"));
    const policy = makeWebhookDestinationPolicy({ lookup });

    await expect(check(policy, "https://8.8.8.8/hook")).resolves.toEqual({ ok: true });
    await expect(check(policy, "https://[2001:4860:4860::8888]/hook")).resolves.toEqual({
      ok: true,
    });
    expectBlocked(await check(policy, "https://127.0.0.1/hook"));
    expectBlocked(await check(policy, "https://[::1]/hook"));
    expectBlocked(await check(policy, "https://[::ffff:7f00:1]/hook"));
    expectBlocked(await check(policy, "https://[::ffff:0:10.0.0.1]/hook"));
    expectBlocked(await check(policy, "https://[2001:db8::1]/hook"));
    // WHATWG normalises alternate IPv4 spellings before we see the hostname.
    expectBlocked(await check(policy, "https://2130706433/hook"));
    expectBlocked(await check(policy, "https://0x7f000001/hook"));
  });

  it("reports a hostname with no dot as invalid without resolving", async () => {
    const lookup: WebhookAddressLookup = () => Effect.die("must not resolve a single label");
    const policy = makeWebhookDestinationPolicy({ lookup });

    const result = await check(policy, "https://intranet/hook");

    expect(result).toEqual({
      ok: false,
      message: "Webhook URLs must use a fully-qualified hostname",
      retryable: false,
    });
  });

  it("respects the record TTL before resolving again", async () => {
    let now = 1_000;
    const { lookup, calls } = answer({
      "hooks.example.com": [publicAddress("93.184.216.34", 30)],
    });
    const policy = makeWebhookDestinationPolicy({
      lookup,
      cache: new WebhookDestinationCache(),
      now: () => now,
    });

    await check(policy, "https://hooks.example.com/hook");
    now += 29_999;
    await check(policy, "https://hooks.example.com/hook");
    expect(calls).toHaveLength(1);

    now += 1;
    await check(policy, "https://hooks.example.com/hook");
    expect(calls).toHaveLength(2);
  });

  it("does not cache a zero-TTL answer", async () => {
    const { lookup, calls } = answer({
      "hooks.example.com": [publicAddress("93.184.216.34", 0)],
    });
    const policy = makeWebhookDestinationPolicy({ lookup });

    await check(policy, "https://hooks.example.com/hook");
    await check(policy, "https://hooks.example.com/hook");
    expect(calls).toHaveLength(2);
  });

  it("caps a long DNS TTL so a rebinding record is re-checked", async () => {
    let now = 0;
    const { lookup, calls } = answer({
      "hooks.example.com": [publicAddress("93.184.216.34", 86_400)],
    });
    const policy = makeWebhookDestinationPolicy({
      lookup,
      now: () => now,
      maxTtlMs: 1_000,
    });

    await check(policy, "https://hooks.example.com/hook");
    now = 1_001;
    await check(policy, "https://hooks.example.com/hook");
    expect(calls).toHaveLength(2);
  });
});

type DohBody = {
  readonly Status: number;
  readonly Answer?: ReadonlyArray<{ readonly type: number; readonly TTL?: number; readonly data: string }>;
};

describe("webhook DNS-over-HTTPS lookup", () => {
  const accepts: Array<string | undefined> = [];
  const jsonClient = (answers: Record<string, DohBody>) =>
    HttpClient.make((request) => {
      accepts.push(request.headers.accept);
      const url = new URL(request.url);
      const key = `${url.searchParams.get("name")}:${url.searchParams.get("type")}`;
      const body = answers[key] ?? { Status: 0 };

      return Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify(body), {
            status: 200,
            headers: { "content-type": "application/dns-json" },
          }),
        ),
      );
    });

  it("maps A, AAAA and CNAME records and follows the chain", async () => {
    const client = jsonClient({
      "hooks.example.com:A": {
        Status: 0,
        Answer: [{ type: 5, TTL: 20, data: "edge.example.net." }],
      },
      "edge.example.net:A": {
        Status: 0,
        Answer: [{ type: 1, TTL: 30, data: "93.184.216.34" }],
      },
      "edge.example.net:AAAA": {
        Status: 0,
        Answer: [{ type: 28, TTL: 30, data: "2606:2800:220:1:248:1893:25c8:1946" }],
      },
    });

    accepts.length = 0;
    const result = await runWith(
      Effect.gen(function* () {
        const lookup = makeDohWebhookAddressLookup();
        const policy = makeWebhookDestinationPolicy({ lookup });

        return yield* policy.check("https://hooks.example.com/hook");
      }),
      client,
    );

    expect(result).toEqual({ ok: true });
    // Cloudflare's JSON DoH endpoint returns HTTP 400 for application/json.
    expect(accepts.length).toBeGreaterThan(0);
    expect(accepts.every((accept) => accept === "application/dns-json")).toBe(true);
  });

  it("treats a non-success DNS status as a failure", async () => {
    const client = jsonClient({ "missing.example.com:A": { Status: 3 } });

    const result = await runWith(
      Effect.gen(function* () {
        const lookup = makeDohWebhookAddressLookup();
        const policy = makeWebhookDestinationPolicy({ lookup });

        return yield* policy.check("https://missing.example.com/hook");
      }),
      client,
    );

    expect(result).toMatchObject({ ok: false, retryable: true });
  });
});
