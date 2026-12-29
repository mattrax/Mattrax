import { Context, Effect, Layer } from "effect";
import { Database } from "../platform/store";

const make = Effect.gen(function* () {
  const db = yield* Database;
  const query = <A>(promise: () => Promise<A>) => Effect.orDie(Effect.tryPromise(promise));
  const all = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).all<T>()).pipe(Effect.map((result) => result.results));
  const run = (sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).run()).pipe(Effect.asVoid);

  const recordRoute = (accountId: string, keyId: string, now: number) =>
    run(
      "INSERT INTO account_servers (account_id, server_key, issued_at) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM user WHERE id = ?1) ON CONFLICT (account_id, server_key) DO UPDATE SET issued_at = excluded.issued_at",
      accountId,
      keyId,
      now,
    );

  const routesOf = (accountId: string) =>
    all<{ readonly server_key: string }>("SELECT server_key FROM account_servers WHERE account_id = ?1 ORDER BY server_key", accountId).pipe(
      Effect.map((rows) => rows.map((row) => row.server_key)),
    );

  const forgetRoute = (accountId: string, keyId: string) => run("DELETE FROM account_servers WHERE account_id = ?1 AND server_key = ?2", accountId, keyId);

  const forgetBefore = (cutoff: number) => run("DELETE FROM account_servers WHERE issued_at < ?1", cutoff);

  return { recordRoute, routesOf, forgetRoute, forgetBefore } as const;
});

export class TenantStore extends Context.Service<TenantStore, Effect.Success<typeof make>>()("mattrax/services/TenantStore") {
  static readonly layer = Layer.effect(TenantStore, make);
}
