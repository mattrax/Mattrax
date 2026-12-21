/** D1 persistence for APNs signing links, codes, sessions and rate limits. */
import { Context, Effect, Layer } from "effect";
import { base64ToBytes, bytesToBase64 } from "./apple";
import type { LinkState } from "./api";

/** Wrong code submissions allowed before a code stops working. */
export const MAX_CODE_ATTEMPTS = 5;

export interface LinkRecord {
  readonly id: string;
  readonly csrDer: Uint8Array<ArrayBuffer>;
  readonly csrSha256: string;
  readonly tenantName: string;
  readonly serverOrigin: string;
  readonly pollTokenHash: string;
  readonly state: LinkState;
  readonly plist: Uint8Array<ArrayBuffer> | null;
  readonly verifiedEmail: string | null;
  readonly createdAt: number;
  readonly expiresAt: number;
  readonly signedAt: number | null;
}

export interface NewLink {
  readonly id: string;
  readonly csrDer: Uint8Array<ArrayBuffer>;
  readonly csrSha256: string;
  readonly tenantName: string;
  readonly serverOrigin: string;
  readonly pollTokenHash: string;
  readonly createdAt: number;
  readonly expiresAt: number;
}

export interface NewCode {
  readonly id: string;
  readonly linkId: string;
  readonly email: string;
  /** Hash of the code bound to its link and email. The code itself is never stored. */
  readonly codeHash: string;
  readonly createdAt: number;
  readonly expiresAt: number;
}

export interface SessionRecord {
  readonly linkId: string;
  readonly email: string;
  readonly expiresAt: number;
}

export type VerifyOutcome =
  | { readonly _tag: "Ok" }
  | { readonly _tag: "Wrong"; readonly attemptsLeft: number }
  /** Missing, expired, consumed or out of attempts. */
  | { readonly _tag: "Gone" };

interface LinkRow {
  id: string;
  csr_der: string;
  csr_sha256: string;
  tenant_name: string;
  server_origin: string;
  poll_token_hash: string;
  state: LinkState;
  plist: string | null;
  verified_email: string | null;
  created_at: number;
  expires_at: number;
  signed_at: number | null;
}

interface CodeRow {
  id: string;
  code_hash: string;
  attempts: number;
  expires_at: number;
}

/** The D1 database holding the services tables. */
export class Database extends Context.Service<Database, D1Database>()("mattrax/services/Database") {}

/** Constant-time comparison of two strings of equal length. */
export function constantTimeEqual(left: string, right: string): boolean {
  if (left.length !== right.length) return false;
  let diff = 0;
  for (let i = 0; i < left.length; i++) diff |= left.charCodeAt(i) ^ right.charCodeAt(i);
  return diff === 0;
}

const make = Effect.gen(function* () {
  const db = yield* Database;
  // Database failures are unexpected; they surface as 500s and in the logs.
  const run = <A>(query: () => Promise<A>) => Effect.orDie(Effect.tryPromise(query));

  const linkCreate = (link: NewLink) =>
    run(() =>
      db
        .prepare(
          "INSERT INTO services_apns_links (id, csr_der, csr_sha256, tenant_name, server_origin, poll_token_hash, state, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8)",
        )
        .bind(
          link.id,
          bytesToBase64(link.csrDer),
          link.csrSha256,
          link.tenantName,
          link.serverOrigin,
          link.pollTokenHash,
          link.createdAt,
          link.expiresAt,
        )
        .run(),
    ).pipe(Effect.asVoid);

  const linkGet = (id: string) =>
    run(() => db.prepare("SELECT * FROM services_apns_links WHERE id = ?1").bind(id).first<LinkRow>()).pipe(
      Effect.map((row): LinkRecord | null =>
        row
          ? {
              id: row.id,
              csrDer: base64ToBytes(row.csr_der),
              csrSha256: row.csr_sha256,
              tenantName: row.tenant_name,
              serverOrigin: row.server_origin,
              pollTokenHash: row.poll_token_hash,
              state: row.state,
              plist: row.plist === null ? null : base64ToBytes(row.plist),
              verifiedEmail: row.verified_email,
              createdAt: row.created_at,
              expiresAt: row.expires_at,
              signedAt: row.signed_at,
            }
          : null,
      ),
    );

  /** Mark a pending link expired. Links in any other state are left alone. */
  const linkExpire = (id: string) =>
    run(() =>
      db.prepare("UPDATE services_apns_links SET state = 'expired' WHERE id = ?1 AND state = 'pending'").bind(id).run(),
    ).pipe(Effect.asVoid);

  /** Mark a pending link signed with its plist. */
  const linkSign = (id: string, plist: Uint8Array<ArrayBuffer>, now: number) =>
    run(() =>
      db
        .prepare(
          "UPDATE services_apns_links SET state = 'signed', plist = ?1, signed_at = ?2 WHERE id = ?3 AND state = 'pending'",
        )
        .bind(bytesToBase64(plist), now, id)
        .run(),
    ).pipe(Effect.asVoid);

  const linkSetVerifiedEmail = (id: string, email: string) =>
    run(() => db.prepare("UPDATE services_apns_links SET verified_email = ?1 WHERE id = ?2").bind(email, id).run()).pipe(
      Effect.asVoid,
    );

  const codeCreate = (code: NewCode) =>
    run(() =>
      db
        .prepare(
          "INSERT INTO services_apns_codes (id, link_id, email, code_hash, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(code.id, code.linkId, code.email, code.codeHash, code.createdAt, code.expiresAt)
        .run(),
    ).pipe(Effect.asVoid);

  /** Consume every outstanding code for this link and email, so only the newest works. */
  const codeInvalidate = (linkId: string, email: string, now: number) =>
    run(() =>
      db
        .prepare(
          "UPDATE services_apns_codes SET consumed_at = ?1 WHERE link_id = ?2 AND email = ?3 AND consumed_at IS NULL",
        )
        .bind(now, linkId, email)
        .run(),
    ).pipe(Effect.asVoid);

  /**
   * Check the newest outstanding code for this link and email. A match
   * consumes it; a mismatch counts an attempt. Both updates are conditional,
   * so concurrent requests cannot use a code twice or exceed the attempts.
   */
  const codeVerify = (linkId: string, email: string, codeHash: string, now: number) =>
    Effect.gen(function* () {
      const row = yield* run(() =>
        db
          .prepare(
            "SELECT id, code_hash, attempts, expires_at FROM services_apns_codes WHERE link_id = ?1 AND email = ?2 AND consumed_at IS NULL ORDER BY created_at DESC, id DESC LIMIT 1",
          )
          .bind(linkId, email)
          .first<CodeRow>(),
      );
      if (!row || now >= row.expires_at || row.attempts >= MAX_CODE_ATTEMPTS) {
        return { _tag: "Gone" } as VerifyOutcome;
      }
      if (constantTimeEqual(row.code_hash, codeHash)) {
        const result = yield* run(() =>
          db
            .prepare(
              "UPDATE services_apns_codes SET consumed_at = ?1 WHERE id = ?2 AND consumed_at IS NULL AND code_hash = ?3",
            )
            .bind(now, row.id, codeHash)
            .run(),
        );
        return (result.meta.changes > 0 ? { _tag: "Ok" } : { _tag: "Gone" }) as VerifyOutcome;
      }
      const updated = yield* run(() =>
        db
          .prepare(
            "UPDATE services_apns_codes SET attempts = attempts + 1 WHERE id = ?1 AND consumed_at IS NULL AND attempts < ?2 RETURNING attempts",
          )
          .bind(row.id, MAX_CODE_ATTEMPTS)
          .first<{ attempts: number }>(),
      );
      if (!updated) return { _tag: "Gone" } as VerifyOutcome;
      return { _tag: "Wrong", attemptsLeft: Math.max(0, MAX_CODE_ATTEMPTS - updated.attempts) } as VerifyOutcome;
    });

  const sessionCreate = (tokenHash: string, session: SessionRecord, now: number) =>
    run(() =>
      db
        .prepare(
          "INSERT INTO services_apns_sessions (token_hash, link_id, email, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(tokenHash, session.linkId, session.email, now, session.expiresAt)
        .run(),
    ).pipe(Effect.asVoid);

  const sessionGet = (tokenHash: string) =>
    run(() =>
      db
        .prepare("SELECT link_id, email, expires_at FROM services_apns_sessions WHERE token_hash = ?1")
        .bind(tokenHash)
        .first<{ link_id: string; email: string; expires_at: number }>(),
    ).pipe(
      Effect.map((row): SessionRecord | null =>
        row ? { linkId: row.link_id, email: row.email, expiresAt: row.expires_at } : null,
      ),
    );

  /** Count a hit against `key` in the current fixed window. Returns whether it is within `limit`. */
  const rateLimitHit = (key: string, limit: number, windowSeconds: number, now: number) => {
    const windowStart = now - (now % windowSeconds);
    return run(() =>
      db
        .prepare(
          "INSERT INTO services_apns_rate_limits (key, window_start, count) VALUES (?1, ?2, 1) ON CONFLICT(key, window_start) DO UPDATE SET count = count + 1 RETURNING count",
        )
        .bind(key, windowStart)
        .first<{ count: number }>(),
    ).pipe(Effect.map((row) => (row?.count ?? 1) <= limit));
  };

  return {
    linkCreate,
    linkGet,
    linkExpire,
    linkSign,
    linkSetVerifiedEmail,
    codeCreate,
    codeInvalidate,
    codeVerify,
    sessionCreate,
    sessionGet,
    rateLimitHit,
  } as const;
});

export class ApnsStore extends Context.Service<ApnsStore, Effect.Success<typeof make>>()(
  "mattrax/services/ApnsStore",
) {
  static readonly layer = Layer.effect(ApnsStore, make);
}
