import { Clock, Effect } from "effect";
import { array, assert, asyncProperty, boolean, constantFrom, record, uniqueArray } from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import type { JsonObject } from "./protocol";
import type { RequestOutcome } from "./connections";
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

const world = () => {
  const db = migratedDatabase();
  let now = 1_800_000_000;
  const layer = testServices(db, { hostedServerKeys: [HOSTED] });
  const run = <A, E>(effect: Effect.Effect<A, E, never>) => Effect.runPromise(Effect.provideService(effect, Clock.Clock, clockAt(() => now)));
  const send = (key: string, type: string, body: unknown, reserve: Effect.Effect<boolean> = Effect.succeed(true)) =>
    run(handleServerRequest(key, type, body, reserve).pipe(Effect.provide(layer)));
  const connect = (key: string) => run(serverConnected(key, "public").pipe(Effect.provide(layer)));
  return { db, send, connect, advance: (seconds: number) => (now += seconds) };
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
    expect(first.followUps).toEqual([{ type: "set_limit", body: { tenant_id: TENANT_IDS[0], limit: 5 } }]);
    const again = await send(HOSTED, "tenants", {
      tenants: [
        { id: TENANT_IDS[0], name: "A", deleted: false, access: [] },
        { id: TENANT_IDS[1], name: "B", deleted: false, access: [] },
      ],
    });
    expect(again.followUps).toEqual([{ type: "set_limit", body: { tenant_id: TENANT_IDS[1], limit: 5 } }]);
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
    expect(String(first.claim_url)).toMatch(/^https:\/\/mattrax\.app\/services\/claim\?code=[A-Z0-9]{4}-[A-Z0-9]{4}$/);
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
});
