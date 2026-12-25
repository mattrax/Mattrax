import { Context, Data, Effect, Layer } from "effect";
import { LIVE_SUBSCRIPTION_STATUSES } from "./constants";
import type { MattraxAccount } from "./matching";
import { accountKeys } from "./matching";
import type { PublishedTenant } from "./protocol";
import { MAX_SERVER_ACCESS_ENTRIES } from "./protocol";
import { Database } from "./store";

export interface ServerRow {
  readonly key_id: string;
  readonly public_key: string;
  readonly origin: string | null;
  readonly version: string | null;
  readonly last_seen_at: number;
  readonly owner_user_id: string | null;
  readonly claim_code: string | null;
  readonly claim_expires_at: number | null;
  readonly origin_confirmed: number;
  readonly limits_version: number;
}

export interface TenantRow {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly deleted: number;
  readonly purged: number;
  readonly updated_at: number;
  readonly stripe_customer_id: string | null;
  readonly stripe_subscription_id: string | null;
  readonly subscription_status: string | null;
}

export class TooManyAccessEntries extends Data.TaggedError("TooManyAccessEntries")<{ readonly count: number }> {}

export interface TenantPermissions {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly permissions: readonly string[];
}

export interface LimitsState {
  readonly limits_version: number;
  readonly subscribed: readonly string[];
}

const LIVE_SQL = LIVE_SUBSCRIPTION_STATUSES.map((status) => `'${status}'`).join(", ");

const make = Effect.gen(function* () {
  const db = yield* Database;
  const query = <A>(promise: () => Promise<A>) => Effect.orDie(Effect.tryPromise(promise));
  const all = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).all<T>()).pipe(Effect.map((result) => result.results));
  const first = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).first<T>());
  const run = (sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).run()).pipe(Effect.asVoid);

  const server = (keyId: string) => first<ServerRow>("SELECT * FROM servers WHERE key_id = ?1", keyId);

  const recordConnected = (keyId: string, publicKey: string, now: number) =>
    run(
      "INSERT INTO servers (key_id, public_key, last_seen_at) VALUES (?1, ?2, ?3) ON CONFLICT (key_id) DO UPDATE SET last_seen_at = ?3",
      keyId,
      publicKey,
      now,
    );

  const limitsState = (keyId: string) =>
    first<{ limits_version: number; subscribed: string }>(
      `SELECT limits_version, (SELECT json_group_array(tenant_id) FROM (SELECT tenant_id FROM tenants WHERE server_key = ?1 AND subscription_status IN (${LIVE_SQL}) ORDER BY tenant_id)) AS subscribed FROM servers WHERE key_id = ?1`,
      keyId,
    ).pipe(Effect.map((row): LimitsState | null => (row ? { limits_version: row.limits_version, subscribed: JSON.parse(row.subscribed) as string[] } : null)));

  const touch = (keyId: string, now: number) => run("UPDATE servers SET last_seen_at = ?2 WHERE key_id = ?1", keyId, now);

  const recordHello = (keyId: string, origin: string, version: string, now: number) =>
    run(
      "UPDATE servers SET origin_confirmed = CASE WHEN origin IS ?2 THEN origin_confirmed ELSE 0 END, origin = ?2, version = ?3, last_seen_at = ?4 WHERE key_id = ?1",
      keyId,
      origin,
      version,
      now,
    );

  const setOriginConfirmed = (keyId: string, origin: string, confirmed: boolean) =>
    run("UPDATE servers SET origin_confirmed = ?3 WHERE key_id = ?1 AND origin = ?2", keyId, origin, confirmed ? 1 : 0);

  const issueClaimCode = (keyId: string, code: string, now: number, expiresAt: number) =>
    run(
      "UPDATE servers SET claim_code = ?2, claim_expires_at = ?4 WHERE key_id = ?1 AND owner_user_id IS NULL AND (claim_code IS NULL OR claim_expires_at IS NULL OR claim_expires_at <= ?3)",
      keyId,
      code,
      now,
      expiresAt,
    );

  const claim = (code: string, userId: string, now: number) =>
    first<{ key_id: string; origin: string | null }>(
      "UPDATE servers SET owner_user_id = ?2, claim_code = NULL, claim_expires_at = NULL WHERE claim_code = ?1 AND claim_expires_at > ?3 AND owner_user_id IS NULL RETURNING key_id, origin",
      code,
      userId,
      now,
    );

  const tenantsOf = (keyId: string) => all<TenantRow>("SELECT * FROM tenants WHERE server_key = ?1 ORDER BY tenant_id", keyId);

  const tenant = (keyId: string, tenantId: string) =>
    first<TenantRow>("SELECT * FROM tenants WHERE server_key = ?1 AND tenant_id = ?2", keyId, tenantId);

  const replaceTenants = (keyId: string, tenants: readonly PublishedTenant[], now: number) =>
    Effect.gen(function* () {
      const count = tenants.reduce((sum, tenant) => sum + tenant.access.length, 0);
      if (count > MAX_SERVER_ACCESS_ENTRIES) return yield* new TooManyAccessEntries({ count });
      const before = yield* all<{ tenant_id: string }>("SELECT tenant_id FROM tenants WHERE server_key = ?1 AND purged = 0", keyId);
      const published = new Set(tenants.map((tenant) => tenant.id));
      yield* query(() =>
        db.batch([
          db.prepare("DELETE FROM tenant_access WHERE server_key = ?1").bind(keyId),
          db.prepare("UPDATE tenants SET deleted = 1, purged = 1, updated_at = ?2 WHERE server_key = ?1 AND purged = 0").bind(keyId, now),
          ...tenants.flatMap((tenant) => [
            db
              .prepare(
                "INSERT INTO tenants (server_key, tenant_id, name, deleted, purged, updated_at) VALUES (?1, ?2, ?3, ?4, 0, ?5) ON CONFLICT (server_key, tenant_id) DO UPDATE SET name = excluded.name, deleted = excluded.deleted, purged = 0, updated_at = excluded.updated_at",
              )
              .bind(keyId, tenant.id, tenant.name, tenant.deleted ? 1 : 0, now),
            db
              .prepare(
                "INSERT INTO tenant_access (server_key, tenant_id, kind, value, permissions) SELECT ?1, ?2, json_extract(entry.value, '$.kind'), json_extract(entry.value, '$.value'), json(json_extract(entry.value, '$.permissions')) FROM json_each(?3) AS entry",
              )
              .bind(keyId, tenant.id, JSON.stringify(tenant.access.map((entry) => ({ kind: entry.kind, value: entry.value, permissions: entry.permissions })))),
          ]),
        ]),
      );
      return before.map((row) => row.tenant_id).filter((tenantId) => !published.has(tenantId));
    });

  const accessFor = (account: MattraxAccount) =>
    Effect.gen(function* () {
      const keys = accountKeys(account);
      const rows = yield* all<{ server_key: string; tenant_id: string; permissions: string }>(
        "SELECT access.server_key, access.tenant_id, access.permissions FROM tenant_access AS access JOIN servers ON servers.key_id = access.server_key WHERE (access.kind = 'subject' AND access.value = ?1) OR (access.kind = 'email' AND access.value = ?2) OR (access.kind = 'email_domain' AND access.value = ?3 AND servers.origin_confirmed = 1) ORDER BY access.server_key, access.tenant_id",
        keys.subject,
        keys.email,
        keys.emailDomain,
      );
      const merged = new Map<string, { server_key: string; tenant_id: string; permissions: Set<string> }>();
      for (const row of rows) {
        const key = `${row.server_key}/${row.tenant_id}`;
        const entry = merged.get(key) ?? { server_key: row.server_key, tenant_id: row.tenant_id, permissions: new Set<string>() };
        for (const permission of JSON.parse(row.permissions) as string[]) entry.permissions.add(permission);
        merged.set(key, entry);
      }
      return [...merged.values()].flatMap((entry): TenantPermissions[] =>
        entry.permissions.size > 0 ? [{ server_key: entry.server_key, tenant_id: entry.tenant_id, permissions: [...entry.permissions].sort() }] : [],
      );
    });

  const permissionsOn = (account: MattraxAccount, keyId: string, tenantId: string) =>
    accessFor(account).pipe(
      Effect.map((tenants) => tenants.find((entry) => entry.server_key === keyId && entry.tenant_id === tenantId)?.permissions ?? []),
    );

  const liveTenantsOf = (keyId: string) => all<{ tenant_id: string }>("SELECT tenant_id FROM tenants WHERE server_key = ?1 AND deleted = 0", keyId).pipe(Effect.map((rows) => new Set(rows.map((row) => row.tenant_id))));

  const setCustomer = (keyId: string, tenantId: string, customer: string) =>
    run("UPDATE tenants SET stripe_customer_id = ?3 WHERE server_key = ?1 AND tenant_id = ?2 AND stripe_customer_id IS NULL", keyId, tenantId, customer);

  const tenantByCustomer = (customer: string) => first<TenantRow>("SELECT * FROM tenants WHERE stripe_customer_id = ?1", customer);

  const setSubscription = (keyId: string, tenantId: string, subscriptionId: string | null, status: string | null) =>
    query(() =>
      db.batch([
        db
          .prepare("UPDATE tenants SET stripe_subscription_id = ?3, subscription_status = ?4 WHERE server_key = ?1 AND tenant_id = ?2")
          .bind(keyId, tenantId, subscriptionId, status),
        db.prepare("UPDATE servers SET limits_version = limits_version + 1 WHERE key_id = ?1").bind(keyId),
      ]),
    ).pipe(Effect.asVoid);

  const billedTenants = () => all<TenantRow>("SELECT * FROM tenants WHERE stripe_customer_id IS NOT NULL ORDER BY server_key, tenant_id");

  const servers = () => all<ServerRow>("SELECT * FROM servers ORDER BY key_id");

  return {
    server,
    recordConnected,
    limitsState,
    touch,
    recordHello,
    setOriginConfirmed,
    issueClaimCode,
    claim,
    tenantsOf,
    tenant,
    replaceTenants,
    accessFor,
    permissionsOn,
    liveTenantsOf,
    setCustomer,
    tenantByCustomer,
    setSubscription,
    billedTenants,
    servers,
  } as const;
});

export class TenantStore extends Context.Service<TenantStore, Effect.Success<typeof make>>()("mattrax/services/TenantStore") {
  static readonly layer = Layer.effect(TenantStore, make);
}
