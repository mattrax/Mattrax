import { Clock, Effect } from "effect";
import { array, assert, asyncProperty, boolean, constantFrom, record, uniqueArray } from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import type { JsonObject } from "./protocol";
import type { RequestOutcome } from "./connections";
import { MAX_SERVER_ACCESS_ENTRIES } from "./protocol";
import type { MessageResult } from "./server-messages";
import { APNS_SIGNS_PER_DAY, handleServerRequest, serverConnected } from "./server-messages";
import { migratedDatabase, testServices } from "./test-d1";

const KEY = `sha256:${"b".repeat(64)}`;
const HOSTED = `sha256:${"c".repeat(64)}`;
const TENANT_IDS = ["tnt_01ARZ3NDEKTSV4RRFFQ69G5FA0", "tnt_01ARZ3NDEKTSV4RRFFQ69G5FA1", "tnt_01ARZ3NDEKTSV4RRFFQ69G5FA2"];

const clockAt = (now: () => number): Clock.Clock => ({
  currentTimeMillisUnsafe: () => now() * 1000,
  currentTimeMillis: Effect.sync(() => now() * 1000),
  currentTimeNanosUnsafe: () => BigInt(now()) * 1_000_000_000n,
  currentTimeNanos: Effect.sync(() => BigInt(now()) * 1_000_000_000n),
  monotonicTimeNanosUnsafe: () => BigInt(now()) * 1_000_000_000n,
  monotonicTimeNanos: Effect.sync(() => BigInt(now()) * 1_000_000_000n),
  sleep: () => Effect.void,
});

interface WorldOptions {
  readonly probe?: (origin: string) => string | null;
  readonly burst?: (key: string) => boolean;
  readonly roundTrip?: () => Promise<void>;
}

const world = (options: WorldOptions = {}) => {
  const db = migratedDatabase();
  let now = 1_800_000_000;
  const layer = testServices(db, { hostedServerKeys: [HOSTED], ...options });
  const run = <A, E>(effect: Effect.Effect<A, E, never>) => Effect.runPromise(Effect.provideService(effect, Clock.Clock, clockAt(() => now)));
  const send = (key: string, type: string, body: unknown, reserve: Effect.Effect<boolean> = Effect.succeed(true), ip: string | null = null) =>
    run(handleServerRequest(key, type, body, { reserveApns: reserve, ip }).pipe(Effect.provide(layer)));
  const after = (result: MessageResult) => (result.after ? run(result.after.pipe(Effect.provide(layer))) : Promise.resolve());
  const connect = (key: string, ip: string | null = null) => run(serverConnected(key, "public", ip).pipe(Effect.provide(layer)));
  return { db, send, after, connect, advance: (seconds: number) => (now += seconds) };
};

const ok = (outcome: RequestOutcome) => {
  if (!("ok" in outcome)) throw new Error(`expected ok, got ${JSON.stringify(outcome)}`);
  return outcome.ok as JsonObject;
};

const accessEntry = record({
  kind: constantFrom("subject", "email", "email_domain"),
  value: constantFrom("usr_1", "ada@acme.com", "acme.com"),
  permissions: uniqueArray(constantFrom("billing:manage", "tenants:write", "devices:self-enroll"), { maxLength: 2 }),
}).map((entry) => ({ [entry.kind]: entry.kind === "subject" ? "usr_1" : entry.kind === "email" ? "ada@acme.com" : "acme.com", permissions: entry.permissions }));

const snapshot = uniqueArray(constantFrom(...TENANT_IDS), { maxLength: 3 }).chain((ids) =>
  array(record({ deleted: boolean(), access: array(accessEntry, { maxLength: 3 }) }), { minLength: ids.length, maxLength: ids.length }).map((tenants) =>
    tenants.map((tenant, index) => ({ id: ids[index] ?? "", name: `Tenant ${index}`, deleted: tenant.deleted, access: tenant.access })),
  ),
);

const rows = (db: ReturnType<typeof migratedDatabase>, key: string) => ({
  tenants: db
    .prepare("SELECT tenant_id, name, deleted, stripe_customer_id, stripe_subscription_id, subscription_status FROM tenants WHERE server_key = ?1 ORDER BY tenant_id")
    .all(key),
  access: db.prepare("SELECT tenant_id, kind, value, permissions FROM tenant_access WHERE server_key = ?1 ORDER BY tenant_id, kind, value, permissions").all(key),
});

type Snapshot = readonly { id: string; name: string; deleted: boolean; access: readonly JsonObject[] }[];

const billed = (key: string, tenantId: string) => ({ stripe_customer_id: `cus_${key}_${tenantId}`, stripe_subscription_id: `sub_${tenantId}`, subscription_status: "active" });

const bill = (db: ReturnType<typeof migratedDatabase>, key: string) =>
  db
    .prepare(
      "UPDATE tenants SET stripe_customer_id = 'cus_' || server_key || '_' || tenant_id, stripe_subscription_id = 'sub_' || tenant_id, subscription_status = 'active' WHERE server_key = ?1 AND stripe_customer_id IS NULL",
    )
    .run(key);

const expectedRows = (key: string, snapshots: readonly Snapshot[]) => {
  const tenants = snapshots.at(-1) ?? [];
  const seen = new Map<string, string>();
  for (const snapshot of snapshots) for (const tenant of snapshot) seen.set(tenant.id, tenant.name);
  return {
    tenants: [...seen]
      .map(([id, name]) => {
        const last = tenants.find((tenant) => tenant.id === id);
        return { tenant_id: id, name: last?.name ?? name, deleted: !last || last.deleted ? 1 : 0, ...billed(key, id) };
      })
      .sort((a, b) => a.tenant_id.localeCompare(b.tenant_id)),
    access: accessRows(tenants),
  };
};

const accessRows = (tenants: Snapshot) =>
  tenants
    .flatMap((tenant) =>
      tenant.access.map((entry) => {
        const kind = Object.keys(entry).find((name) => name !== "permissions") ?? "";
        return { tenant_id: tenant.id, kind, value: String(entry[kind]), permissions: JSON.stringify([...(entry.permissions as string[])].sort()) };
      }),
    )
    .sort((a, b) => a.tenant_id.localeCompare(b.tenant_id) || a.kind.localeCompare(b.kind) || a.value.localeCompare(b.value) || a.permissions.localeCompare(b.permissions));

describe("server requests", () => {
  it("leaves the last snapshot's tenants and access in D1 after any sequence of snapshots, marks the rest deleted, keeps billing, and never touches another server's rows", async () => {
    await assert(
      asyncProperty(array(snapshot, { minLength: 1, maxLength: 5 }), snapshot, async (snapshots, other) => {
        const { db, send, connect } = world();
        await connect(KEY);
        await connect(HOSTED);
        ok(await send(HOSTED, "tenants", { tenants: other }).then((handled) => handled.reply));
        bill(db, HOSTED);
        for (const tenants of snapshots) {
          ok((await send(KEY, "tenants", { tenants })).reply);
          bill(db, KEY);
        }
        expect(rows(db, KEY)).toEqual(expectedRows(KEY, snapshots));
        expect(rows(db, HOSTED)).toEqual(expectedRows(HOSTED, [other]));
        db.close();
      }),
      { numRuns: 40 },
    );
  }, 60_000);

  it("keeps the previous snapshot when a snapshot is invalid", async () => {
    const { db, send, connect } = world();
    await connect(KEY);
    const tenants = [{ id: TENANT_IDS[0], name: "Acme", deleted: false, access: [{ subject: "usr_1", permissions: ["tenants:write"] }] }];
    await send(KEY, "tenants", { tenants });
    const refused = await send(KEY, "tenants", { tenants: [{ ...tenants[0], access: [{ subject: "usr_1", email: "a@b.c", permissions: [] }] }] });
    expect(refused.reply).toMatchObject({ error: { code: "invalid_request" } });
    expect(rows(db, KEY).access).toHaveLength(1);
  });

  it("asks a hosted server to limit each tenant it publishes for the first time", async () => {
    const { send, connect } = world();
    await connect(HOSTED);
    await connect(KEY);
    const first = await send(HOSTED, "tenants", { tenants: [{ id: TENANT_IDS[0], name: "A", deleted: false, access: [] }] });
    expect(first.followUps).toEqual([{ type: "set_limit", body: { tenant_id: TENANT_IDS[0], limit: 5, version: 1 } }]);
    const again = await send(HOSTED, "tenants", {
      tenants: [
        { id: TENANT_IDS[0], name: "A", deleted: false, access: [] },
        { id: TENANT_IDS[1], name: "B", deleted: false, access: [] },
      ],
    });
    expect(again.followUps).toEqual([{ type: "set_limit", body: { tenant_id: TENANT_IDS[1], limit: 5, version: 1 } }]);
    const selfHosted = await send(KEY, "tenants", { tenants: [{ id: TENANT_IDS[0], name: "A", deleted: false, access: [] }] });
    expect(selfHosted.followUps).toEqual([]);
  });

  it("gives an unclaimed self-hosted server one claim link a day, and none once claimed or hosted", async () => {
    const { db, send, connect, advance } = world();
    await connect(KEY);
    await connect(HOSTED);
    const hello = { origin: "https://mdm.acme.com", version: "0.1.0" };
    const first = ok((await send(KEY, "hello", hello)).reply);
    expect(first).toMatchObject({ hosted: false, claimed: false, limits: [] });
    expect(String(first.claim_url)).toMatch(/^https:\/\/mattrax\.app\/services\/claim\?code=[A-Z0-9]{4}-[A-Z0-9]{4}-[A-Z0-9]{4}$/);
    advance(23 * 3600);
    expect(ok((await send(KEY, "hello", hello)).reply).claim_url).toBe(first.claim_url);
    advance(3600);
    const renewed = ok((await send(KEY, "hello", hello)).reply).claim_url;
    expect(renewed).not.toBe(first.claim_url);
    db.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES ('usr_1', 'Ada', 'ada@acme.com', 1, 0, 0)").run();
    db.prepare("UPDATE servers SET owner_user_id = 'usr_1', claim_code = NULL WHERE key_id = ?1").run(KEY);
    expect(ok((await send(KEY, "hello", hello)).reply)).toEqual({ hosted: false, claimed: true, limits: [] });
    expect(ok((await send(HOSTED, "hello", { origin: "https://manage.mattrax.app", version: "0.1.0" })).reply)).toEqual({ hosted: true, claimed: false, limits: [] });
    expect(db.prepare("SELECT origin, version FROM servers WHERE key_id = ?1").get(KEY)).toEqual(hello);
  });

  it("refuses APNs signing past the day's allowance and malformed bodies", async () => {
    const { send, connect } = world();
    await connect(KEY);
    const body = { tenant_id: TENANT_IDS[0], csr: "MIIBfake" };
    expect((await send(KEY, "apns_sign", body, Effect.succeed(false))).reply).toEqual({ error: { code: "rate_limited", message: "Too many APNs signings today" } });
    expect((await send(KEY, "apns_sign", { tenant_id: "contoso", csr: "MIIB" })).reply).toMatchObject({ error: { code: "invalid_request" } });
    expect((await send(KEY, "nope", {})).reply).toMatchObject({ error: { code: "unknown_type" } });
    expect(APNS_SIGNS_PER_DAY).toBe(20);
  });

  it("logs the same claim link from replicas that say hello at the same time", async () => {
    const yieldTurn = () =>
      new Promise<void>((resolve) => {
        setImmediate(resolve);
      });
    const { send, connect } = world({ roundTrip: yieldTurn });
    await connect(KEY);
    const hello = { origin: "https://mdm.acme.com", version: "0.1.0" };
    const replies = await Promise.all([send(KEY, "hello", hello), send(KEY, "hello", hello), send(KEY, "hello", hello)]);
    const urls = new Set(replies.map((result) => ok(result.reply).claim_url));
    expect(urls.size).toBe(1);
  });

  it("confirms an origin only when its health endpoint reports the connecting key, and forgets it when the origin changes", async () => {
    const health = new Map<string, string>([["https://mdm.acme.com", KEY]]);
    const { db, send, after, connect } = world({ probe: (origin) => health.get(origin) ?? null });
    const OTHER = `sha256:${"d".repeat(64)}`;
    await connect(KEY);
    await connect(OTHER);
    const confirmed = () => db.prepare("SELECT key_id, origin_confirmed FROM servers ORDER BY key_id").all();
    await after(await send(KEY, "hello", { origin: "https://mdm.acme.com", version: "0.1.0" }));
    await after(await send(OTHER, "hello", { origin: "https://mdm.acme.com", version: "0.1.0" }));
    expect(confirmed()).toEqual([
      { key_id: KEY, origin_confirmed: 1 },
      { key_id: OTHER, origin_confirmed: 0 },
    ]);
    await send(KEY, "hello", { origin: "https://unreachable.acme.com", version: "0.1.0" });
    expect(confirmed()[0]).toEqual({ key_id: KEY, origin_confirmed: 0 });
    health.set("https://unreachable.acme.com", KEY);
    await after(await send(KEY, "tenants", { tenants: [] }));
    expect(confirmed()[0]).toEqual({ key_id: KEY, origin_confirmed: 1 });
  });

  it("refuses a snapshot with more access entries than a server may publish, keeping the previous one", async () => {
    const { db, send, connect } = world();
    await connect(KEY);
    const entry = (index: number) => ({ email: `user${index}@acme.com`, permissions: ["devices:self-enroll"] });
    ok((await send(KEY, "tenants", { tenants: [{ id: TENANT_IDS[0], name: "A", deleted: false, access: [entry(0)] }] })).reply);
    const perTenant = 1000;
    const ids = Array.from({ length: Math.ceil((MAX_SERVER_ACCESS_ENTRIES + 1) / perTenant) }, (_, index) => `tnt_01ARZ3NDEKTSV4RRFFQ69G5F${"BCDEFGHJKMNPQRST"[index]}0`);
    const tenants = ids.map((id, tenant) => ({
      id,
      name: id,
      deleted: false,
      access: Array.from({ length: perTenant }, (_, index) => entry(tenant * perTenant + index)),
    }));
    expect((await send(KEY, "tenants", { tenants })).reply).toMatchObject({ error: { code: "too_many_access_entries" } });
    expect(rows(db, KEY).access).toHaveLength(1);
  });

  it("limits new server keys and APNs signing per IP, but lets a known key reconnect", async () => {
    const denied = new Set(["server-key-ip:198.51.100.9", "apns-sign-ip:198.51.100.9"]);
    const { db, send, connect } = world({ burst: (key) => !denied.has(key) });
    expect(await connect(KEY, "198.51.100.9")).toBe(false);
    expect(db.prepare("SELECT COUNT(*) AS count FROM servers").get()).toEqual({ count: 0 });
    expect(await connect(KEY, "203.0.113.7")).toBe(true);
    expect(await connect(KEY, "198.51.100.9")).toBe(true);
    const body = { tenant_id: TENANT_IDS[0], csr: "MIIBfake" };
    expect((await send(KEY, "apns_sign", body, Effect.succeed(true), "198.51.100.9")).reply).toMatchObject({ error: { code: "rate_limited" } });
  });
});
