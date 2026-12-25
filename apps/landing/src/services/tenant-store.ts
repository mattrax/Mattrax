import { Context, Effect, Layer } from "effect";
import { LIVE_SUBSCRIPTION_STATUSES } from "./constants";
import { Database } from "./store";

export interface ServerRow {
  readonly key_id: string;
  readonly public_key: string;
  readonly origin: string | null;
  readonly version: string | null;
  readonly last_seen_at: number;
  readonly limits_version: number;
  readonly limits_hosted: number;
}

export interface AccountServerRow {
  readonly server_key: string;
  readonly origin: string;
}

export interface BillingRow {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly stripe_customer_id: string;
  readonly stripe_subscription_id: string | null;
  readonly subscription_status: string | null;
  readonly updated_at: number;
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

  const servers = () => all<ServerRow>("SELECT * FROM servers ORDER BY key_id");

  const recordConnected = (keyId: string, publicKey: string, now: number) =>
    run(
      "INSERT INTO servers (key_id, public_key, last_seen_at) VALUES (?1, ?2, ?3) ON CONFLICT (key_id) DO UPDATE SET last_seen_at = ?3",
      keyId,
      publicKey,
      now,
    );

  const touch = (keyId: string, now: number) => run("UPDATE servers SET last_seen_at = ?2 WHERE key_id = ?1", keyId, now);

  const recordHello = (keyId: string, origin: string, version: string, now: number) =>
    run("UPDATE servers SET origin = ?2, version = ?3, last_seen_at = ?4 WHERE key_id = ?1", keyId, origin, version, now);

  const limitsState = (keyId: string, hosted: boolean) =>
    run("UPDATE servers SET limits_version = limits_version + 1, limits_hosted = ?2 WHERE key_id = ?1 AND limits_hosted != ?2", keyId, hosted ? 1 : 0).pipe(
      Effect.andThen(
        first<{ limits_version: number; subscribed: string }>(
      `SELECT limits_version, (SELECT json_group_array(tenant_id) FROM (SELECT tenant_id FROM tenant_billing WHERE server_key = ?1 AND subscription_status IN (${LIVE_SQL}) ORDER BY tenant_id)) AS subscribed FROM servers WHERE key_id = ?1`,
      keyId,
        ),
      ),
      Effect.map((row): LimitsState | null => (row ? { limits_version: row.limits_version, subscribed: JSON.parse(row.subscribed) as string[] } : null)),
    );

  const recordSignIn = (accountId: string, keyId: string, origin: string, now: number) =>
    run(
      "INSERT INTO account_servers (account_id, server_key, origin, signed_in_at) SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM user WHERE id = ?1) AND EXISTS (SELECT 1 FROM servers WHERE key_id = ?2) ON CONFLICT (account_id, server_key) DO UPDATE SET origin = excluded.origin, signed_in_at = excluded.signed_in_at",
      accountId,
      keyId,
      origin,
      now,
    );

  const forgetSignInsBefore = (cutoff: number) => run("DELETE FROM account_servers WHERE signed_in_at < ?1", cutoff);

  const serversOf = (accountId: string) =>
    all<AccountServerRow>("SELECT server_key, origin FROM account_servers WHERE account_id = ?1 ORDER BY origin, server_key", accountId);

  const forgetSignIn = (accountId: string, keyId: string) => run("DELETE FROM account_servers WHERE account_id = ?1 AND server_key = ?2", accountId, keyId);

  const billing = (keyId: string, tenantId: string) =>
    first<BillingRow>("SELECT * FROM tenant_billing WHERE server_key = ?1 AND tenant_id = ?2", keyId, tenantId);

  const billingOf = (keyId: string) => all<BillingRow>("SELECT * FROM tenant_billing WHERE server_key = ?1 ORDER BY tenant_id", keyId);

  const billingByCustomer = (customer: string) => first<BillingRow>("SELECT * FROM tenant_billing WHERE stripe_customer_id = ?1", customer);

  const billedTenants = () => all<BillingRow>("SELECT * FROM tenant_billing ORDER BY server_key, tenant_id");

  const addCustomer = (keyId: string, tenantId: string, customer: string, now: number) =>
    run(
      "INSERT INTO tenant_billing (server_key, tenant_id, stripe_customer_id, updated_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (server_key, tenant_id) DO NOTHING",
      keyId,
      tenantId,
      customer,
      now,
    );

  const setSubscription = (keyId: string, tenantId: string, subscriptionId: string | null, status: string | null, now: number) =>
    query(() =>
      db.batch([
        db
          .prepare("UPDATE tenant_billing SET stripe_subscription_id = ?3, subscription_status = ?4, updated_at = ?5 WHERE server_key = ?1 AND tenant_id = ?2")
          .bind(keyId, tenantId, subscriptionId, status, now),
        db.prepare("UPDATE servers SET limits_version = limits_version + 1 WHERE key_id = ?1").bind(keyId),
      ]),
    ).pipe(Effect.asVoid);

  return {
    server,
    servers,
    recordConnected,
    touch,
    recordHello,
    limitsState,
    recordSignIn,
    serversOf,
    forgetSignIn,
    forgetSignInsBefore,
    billing,
    billingOf,
    billingByCustomer,
    billedTenants,
    addCustomer,
    setSubscription,
  } as const;
});

export class TenantStore extends Context.Service<TenantStore, Effect.Success<typeof make>>()("mattrax/services/TenantStore") {
  static readonly layer = Layer.effect(TenantStore, make);
}
