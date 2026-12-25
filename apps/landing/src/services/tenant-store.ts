import { Context, Effect, Layer } from "effect";
import { Database } from "./store";

export interface AccountServerRow {
  readonly server_key: string;
  readonly origin: string;
}

const make = Effect.gen(function* () {
  const db = yield* Database;
  const query = <A>(promise: () => Promise<A>) => Effect.orDie(Effect.tryPromise(promise));
  const all = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).all<T>()).pipe(Effect.map((result) => result.results));
  const run = (sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).run()).pipe(Effect.asVoid);

  const recordSignIn = (accountId: string, keyId: string, origin: string, now: number) =>
    run(
      "INSERT INTO account_servers (account_id, server_key, origin, signed_in_at) SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (SELECT 1 FROM user WHERE id = ?1) ON CONFLICT (account_id, server_key) DO UPDATE SET origin = excluded.origin, signed_in_at = excluded.signed_in_at",
      accountId,
      keyId,
      origin,
      now,
    );

  const forgetSignInsBefore = (cutoff: number) => run("DELETE FROM account_servers WHERE signed_in_at < ?1", cutoff);

  const serversOf = (accountId: string) =>
    all<AccountServerRow>("SELECT server_key, origin FROM account_servers WHERE account_id = ?1 ORDER BY origin, server_key", accountId);

  const forgetSignIn = (accountId: string, keyId: string) => run("DELETE FROM account_servers WHERE account_id = ?1 AND server_key = ?2", accountId, keyId);

  return { recordSignIn, serversOf, forgetSignIn, forgetSignInsBefore } as const;
});

export class TenantStore extends Context.Service<TenantStore, Effect.Success<typeof make>>()("mattrax/services/TenantStore") {
  static readonly layer = Layer.effect(TenantStore, make);
}
