import { Clock, Effect } from "effect";
import { describe, expect, it } from "vite-plus/test";
import type { RequestOutcome } from "./connections";
import { APNS_SIGNS_PER_DAY, handleServerRequest, serverConnected } from "./server-messages";
import { migratedDatabase, testServices } from "./test-d1";

const KEY = `sha256:${"b".repeat(64)}`;
const HOSTED = `sha256:${"c".repeat(64)}`;
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FA0";

const clockAt = (now: () => number): Clock.Clock => ({
  currentTimeMillisUnsafe: () => now() * 1000,
  currentTimeMillis: Effect.sync(() => now() * 1000),
  currentTimeNanosUnsafe: () => BigInt(now()) * 1_000_000_000n,
  currentTimeNanos: Effect.sync(() => BigInt(now()) * 1_000_000_000n),
  monotonicTimeNanosUnsafe: () => BigInt(now()) * 1_000_000_000n,
  monotonicTimeNanos: Effect.sync(() => BigInt(now()) * 1_000_000_000n),
  sleep: () => Effect.void,
});

const world = (options: { readonly burst?: (key: string) => boolean; readonly hosted?: readonly string[] } = {}) => {
  const db = migratedDatabase();
  const now = 1_800_000_000;
  const layer = testServices(db, { hostedServerKeys: options.hosted ?? [HOSTED], ...(options.burst ? { burst: options.burst } : null) });
  const run = <A, E>(effect: Effect.Effect<A, E, never>) => Effect.runPromise(Effect.provideService(effect, Clock.Clock, clockAt(() => now)));
  const send = (key: string, type: string, body: unknown, reserve: Effect.Effect<boolean> = Effect.succeed(true), ip: string | null = null) =>
    run(handleServerRequest(key, type, body, { reserveApns: reserve, ip }).pipe(Effect.provide(layer))).then((result) => result.reply);
  const connect = (key: string, ip: string | null = null) => run(serverConnected(key, "public", ip).pipe(Effect.provide(layer)));
  return { db, send, connect };
};

const ok = (outcome: RequestOutcome) => {
  if (!("ok" in outcome)) throw new Error(`expected ok, got ${JSON.stringify(outcome)}`);
  return outcome.ok;
};

describe("server requests", () => {
  it("records the origin from hello and replies with only the server's limits", async () => {
    const { db, send, connect } = world();
    await connect(KEY);
    await connect(HOSTED);
    const hello = { origin: "https://mdm.acme.com", version: "0.1.0" };
    expect(ok(await send(KEY, "hello", hello))).toEqual({ limits: { version: 0, limit: null, exempt: [] } });
    expect(ok(await send(HOSTED, "hello", { origin: "https://manage.mattrax.app", version: "0.1.0" }))).toEqual({ limits: { version: 1, limit: 5, exempt: [] } });
    expect(db.prepare("SELECT origin, version FROM servers WHERE key_id = ?1").get(KEY)).toEqual(hello);
    expect(await send(KEY, "hello", { origin: "https://mdm.acme.com/path", version: "0.1.0" })).toMatchObject({ error: { code: "invalid_request" } });
  });

  it("exempts a hosted server's subscribed tenants in its hello limits", async () => {
    const { db, send, connect } = world();
    await connect(HOSTED);
    db.prepare("INSERT INTO tenant_billing (server_key, tenant_id, stripe_customer_id, stripe_subscription_id, subscription_status, updated_at) VALUES (?1, ?2, 'cus_1', 'sub_1', 'active', 0)").run(HOSTED, TENANT);
    db.prepare("UPDATE servers SET limits_version = 3, limits_hosted = 1 WHERE key_id = ?1").run(HOSTED);
    expect(ok(await send(HOSTED, "hello", { origin: "https://manage.mattrax.app", version: "0.1.0" }))).toEqual({ limits: { version: 3, limit: 5, exempt: [TENANT] } });
  });

  it("gives a server whose key joins or leaves HOSTED_SERVER_KEYS its new limits with a higher version", async () => {
    const hosted: string[] = [];
    const { send, connect } = world({ hosted });
    await connect(KEY);
    const hello = { origin: "https://mdm.acme.com", version: "0.1.0" };
    expect(ok(await send(KEY, "hello", hello))).toEqual({ limits: { version: 0, limit: null, exempt: [] } });
    hosted.push(KEY);
    expect(ok(await send(KEY, "hello", hello))).toEqual({ limits: { version: 1, limit: 5, exempt: [] } });
    expect(ok(await send(KEY, "hello", hello))).toEqual({ limits: { version: 1, limit: 5, exempt: [] } });
    hosted.pop();
    expect(ok(await send(KEY, "hello", hello))).toEqual({ limits: { version: 2, limit: null, exempt: [] } });
  });

  it("refuses malformed signed_in and purged bodies and unknown types", async () => {
    const { send, connect } = world();
    await connect(KEY);
    expect(await send(KEY, "signed_in", { id_token: "" })).toMatchObject({ error: { code: "invalid_request" } });
    expect(await send(KEY, "signed_in", { id_token: "a.b.c" })).toMatchObject({ error: { code: "invalid_token" } });
    expect(await send(KEY, "purged", { tenant_id: "contoso" })).toMatchObject({ error: { code: "invalid_request" } });
    expect(ok(await send(KEY, "purged", { tenant_id: TENANT }))).toEqual({});
    expect(await send(KEY, "tenants", { tenants: [] })).toMatchObject({ error: { code: "unknown_type" } });
  });

  it("refuses APNs signing past the day's allowance and malformed bodies", async () => {
    const { send, connect } = world();
    await connect(KEY);
    const body = { tenant_id: TENANT, csr: "MIIBfake" };
    expect(await send(KEY, "apns_sign", body, Effect.succeed(false))).toEqual({ error: { code: "rate_limited", message: "Too many APNs signings today" } });
    expect(await send(KEY, "apns_sign", { tenant_id: "contoso", csr: "MIIB" })).toMatchObject({ error: { code: "invalid_request" } });
    expect(APNS_SIGNS_PER_DAY).toBe(20);
  });

  it("limits new server keys and APNs signing per IP, but lets a known key reconnect", async () => {
    const denied = new Set(["server-key-ip:198.51.100.9", "apns-sign-ip:198.51.100.9"]);
    const { db, send, connect } = world({ burst: (key) => !denied.has(key) });
    expect(await connect(KEY, "198.51.100.9")).toBe(false);
    expect(db.prepare("SELECT COUNT(*) AS count FROM servers").get()).toEqual({ count: 0 });
    expect(await connect(KEY, "203.0.113.7")).toBe(true);
    expect(await connect(KEY, "198.51.100.9")).toBe(true);
    const body = { tenant_id: TENANT, csr: "MIIBfake" };
    expect(await send(KEY, "apns_sign", body, Effect.succeed(true), "198.51.100.9")).toMatchObject({ error: { code: "rate_limited" } });
  });
});
