import { Context, Effect, Layer } from "effect";
import { Database } from "./store";

const make = Effect.gen(function* () {
  const db = yield* Database;
  const query = <A>(promise: () => Promise<A>) => Effect.orDie(Effect.tryPromise(promise));
  const all = <T>(sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).all<T>()).pipe(Effect.map((result) => result.results));
  const run = (sql: string, ...values: unknown[]) => query(() => db.prepare(sql).bind(...values).run()).pipe(Effect.asVoid);

  const recordRoute = (accountId: string, origin: string, now: number) =>
    run(
      "INSERT INTO account_servers (account_id, origin, issued_at) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM user WHERE id = ?1) ON CONFLICT (account_id, origin) DO UPDATE SET issued_at = excluded.issued_at",
      accountId,
      origin,
      now,
    );

  const routesOf = (accountId: string) =>
    all<{ readonly origin: string }>("SELECT origin FROM account_servers WHERE account_id = ?1 ORDER BY origin", accountId).pipe(
      Effect.map((rows) => rows.map((row) => row.origin)),
    );

  const forgetRoute = (accountId: string, origin: string) => run("DELETE FROM account_servers WHERE account_id = ?1 AND origin = ?2", accountId, origin);

  const announce = (keyId: string, origin: string, now: number) =>
    run(
      "INSERT INTO server_origins (server_key, origin, announced_at) VALUES (?1, ?2, ?3) ON CONFLICT (server_key) DO UPDATE SET origin = excluded.origin, announced_at = excluded.announced_at",
      keyId,
      origin,
      now,
    );

  const announcersOf = (origin: string) =>
    all<{ readonly server_key: string }>("SELECT server_key FROM server_origins WHERE origin = ?1 ORDER BY server_key", origin).pipe(
      Effect.map((rows) => rows.map((row) => row.server_key)),
    );

  const forgetBefore = (cutoff: number) =>
    Effect.all([run("DELETE FROM account_servers WHERE issued_at < ?1", cutoff), run("DELETE FROM server_origins WHERE announced_at < ?1", cutoff)], { discard: true });

  return { recordRoute, routesOf, forgetRoute, announce, announcersOf, forgetBefore } as const;
});

export class TenantStore extends Context.Service<TenantStore, Effect.Success<typeof make>>()("mattrax/services/TenantStore") {
  static readonly layer = Layer.effect(TenantStore, make);
}
