import { Context, Effect, Layer } from "effect";
import type { MattraxAccount } from "./matching";
import { accountKeys } from "./matching";
import type { PublishedTenant } from "./protocol";
import { Database } from "./store";

export interface ServerRow {
  readonly key_id: string;
  readonly public_key: string;
  readonly origin: string | null;
  readonly version: string | null;
  readonly connected: number;
  readonly last_seen_at: number;
  readonly owner_user_id: string | null;
  readonly claim_code: string | null;
  readonly claim_expires_at: number | null;
}

export interface TenantRow {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly deleted: number;
  readonly updated_at: number;
  readonly stripe_customer_id: string | null;
  readonly stripe_subscription_id: string | null;
  readonly subscription_status: string | null;
}

export interface TenantPermissions {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly permissions: readonly string[];
}


const make = Effect.gen(function* () {
  const db = yield* Database;
  const query = <A>(promise: () => Promise<A>) => Effect.orDie(Effect.tryPromise(promise));
  const all = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).all<T>()).pipe(Effect.map((result) => result.results));
  const first = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).first<T>());
  const run = (sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).run()).pipe(Effect.asVoid);

  const server = (keyId: string) => first<ServerRow>("SELECT * FROM servers WHERE key_id = ?1", keyId);

  const serversByOrigin = (origin: string) => all<ServerRow>("SELECT * FROM servers WHERE origin = ?1 ORDER BY key_id", origin);

  const connectedServers = () => all<ServerRow>("SELECT * FROM servers WHERE connected = 1 ORDER BY key_id");

  const recordConnected = (keyId: string, publicKey: string, now: number) =>
    run(
      "INSERT INTO servers (key_id, public_key, connected, last_seen_at) VALUES (?1, ?2, 1, ?3) ON CONFLICT (key_id) DO UPDATE SET connected = 1, last_seen_at = ?3",
      keyId,
      publicKey,
      now,
    );

  const recordDisconnected = (keyId: string, now: number) =>
    run("UPDATE servers SET connected = 0, last_seen_at = ?2 WHERE key_id = ?1", keyId, now);

  const touch = (keyId: string, now: number) => run("UPDATE servers SET last_seen_at = ?2 WHERE key_id = ?1", keyId, now);

  const recordHello = (keyId: string, origin: string, version: string, now: number) =>
    run("UPDATE servers SET origin = ?2, version = ?3, last_seen_at = ?4 WHERE key_id = ?1", keyId, origin, version, now);

  const setClaimCode = (keyId: string, code: string, expiresAt: number) =>
    run("UPDATE servers SET claim_code = ?2, claim_expires_at = ?3 WHERE key_id = ?1 AND owner_user_id IS NULL", keyId, code, expiresAt);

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
    query(() =>
      db.batch([
        db.prepare("DELETE FROM tenant_access WHERE server_key = ?1").bind(keyId),
        db.prepare("UPDATE tenants SET deleted = 1, updated_at = ?2 WHERE server_key = ?1 AND deleted = 0").bind(keyId, now),
        ...tenants.flatMap((published) => [
          db
            .prepare(
              "INSERT INTO tenants (server_key, tenant_id, name, deleted, updated_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (server_key, tenant_id) DO UPDATE SET name = excluded.name, deleted = excluded.deleted, updated_at = excluded.updated_at",
            )
            .bind(keyId, published.id, published.name, published.deleted ? 1 : 0, now),
          ...published.access.map((entry) =>
            db
              .prepare("INSERT INTO tenant_access (server_key, tenant_id, kind, value, permissions) VALUES (?1, ?2, ?3, ?4, ?5)")
              .bind(keyId, published.id, entry.kind, entry.value, JSON.stringify(entry.permissions)),
          ),
        ]),
      ]),
    ).pipe(Effect.asVoid);

  const accessFor = (account: MattraxAccount) =>
    Effect.gen(function* () {
      const keys = accountKeys(account);
      const rows = yield* all<{ server_key: string; tenant_id: string; permissions: string }>(
        "SELECT server_key, tenant_id, permissions FROM tenant_access WHERE (kind = 'subject' AND value = ?1) OR (kind = 'email' AND value = ?2) OR (kind = 'email_domain' AND value = ?3) ORDER BY server_key, tenant_id",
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

  const setCustomer = (keyId: string, tenantId: string, customer: string) =>
    run("UPDATE tenants SET stripe_customer_id = ?3 WHERE server_key = ?1 AND tenant_id = ?2 AND stripe_customer_id IS NULL", keyId, tenantId, customer);

  const tenantByCustomer = (customer: string) => first<TenantRow>("SELECT * FROM tenants WHERE stripe_customer_id = ?1", customer);

  const setSubscription = (keyId: string, tenantId: string, subscriptionId: string | null, status: string | null) =>
    run(
      "UPDATE tenants SET stripe_subscription_id = ?3, subscription_status = ?4 WHERE server_key = ?1 AND tenant_id = ?2",
      keyId,
      tenantId,
      subscriptionId,
      status,
    );

  const billedTenants = () => all<TenantRow>("SELECT * FROM tenants WHERE stripe_customer_id IS NOT NULL ORDER BY server_key, tenant_id");

  return {
    server,
    serversByOrigin,
    connectedServers,
    recordConnected,
    recordDisconnected,
    touch,
    recordHello,
    setClaimCode,
    claim,
    tenantsOf,
    tenant,
    replaceTenants,
    accessFor,
    permissionsOn,
    setCustomer,
    tenantByCustomer,
    setSubscription,
    billedTenants,
  } as const;
});

export class TenantStore extends Context.Service<TenantStore, Effect.Success<typeof make>>()("mattrax/services/TenantStore") {
  static readonly layer = Layer.effect(TenantStore, make);
}
