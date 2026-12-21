/**
 * D1 persistence: the vendor certificate and its renewal upload tokens,
 * Services accounts with their login codes and sessions, and the audit log.
 */
import { Context, Effect, Layer } from "effect";

export interface VendorCertificateRow {
  readonly id: string;
  readonly csrDer: Uint8Array<ArrayBuffer>;
  readonly certificateDer: Uint8Array<ArrayBuffer> | null;
  readonly notAfter: number | null;
  readonly createdAt: number;
}

export interface LiveVendorCertificate extends VendorCertificateRow {
  readonly certificateDer: Uint8Array<ArrayBuffer>;
  readonly notAfter: number;
}

interface Row {
  id: string;
  csr_der: unknown;
  certificate_der: unknown;
  not_after: number | null;
  created_at: number;
}

/** The D1 database holding the services tables. */
export class Database extends Context.Service<Database, D1Database>()("mattrax/services/Database") {}

/** D1 returns BLOBs as ArrayBuffer or number[] depending on the path; node:sqlite as Uint8Array. */
export function blob(value: unknown): Uint8Array<ArrayBuffer> {
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength)) as Uint8Array<ArrayBuffer>;
  if (Array.isArray(value)) return Uint8Array.from(value as number[]);
  throw new Error("expected a BLOB");
}

const fromRow = (row: Row): VendorCertificateRow => ({
  id: row.id,
  csrDer: blob(row.csr_der),
  certificateDer: row.certificate_der === null ? null : blob(row.certificate_der),
  notAfter: row.not_after,
  createdAt: row.created_at,
});

const make = Effect.gen(function* () {
  const db = yield* Database;
  // Database failures are unexpected; they surface as 500s and in the logs.
  const run = <A>(query: () => Promise<A>) => Effect.orDie(Effect.tryPromise(query));

  const live = run(() => db.prepare("SELECT * FROM vendor_certificates WHERE live = 1").first<Row>()).pipe(
    Effect.map((row) => (row ? (fromRow(row) as LiveVendorCertificate) : null)),
  );

  /** The newest CSR still waiting for Apple's certificate. */
  const pending = run(() =>
    db
      .prepare("SELECT * FROM vendor_certificates WHERE certificate_der IS NULL ORDER BY created_at DESC, id DESC LIMIT 1")
      .first<Row>(),
  ).pipe(Effect.map((row) => (row ? fromRow(row) : null)));

  const createPending = (id: string, csrDer: Uint8Array<ArrayBuffer>, now: number) =>
    run(() =>
      db.prepare("INSERT INTO vendor_certificates (id, csr_der, created_at) VALUES (?1, ?2, ?3)").bind(id, csrDer, now).run(),
    ).pipe(Effect.asVoid);

  /**
   * Make the pending row `id` live with its certificate, retire the old live
   * row and delete every upload token, in one transaction. Returns false if
   * the row was no longer pending, in which case nothing changes.
   */
  const activate = (id: string, certificateDer: Uint8Array<ArrayBuffer>, notAfter: number, now: number) =>
    run(() =>
      db.batch([
        // Guarded like the next statement, so a losing concurrent upload
        // cannot retire the certificate the winner just made live.
        db
          .prepare(
            "UPDATE vendor_certificates SET live = 0 WHERE live = 1 AND EXISTS (SELECT 1 FROM vendor_certificates WHERE id = ?1 AND certificate_der IS NULL)",
          )
          .bind(id),
        db
          .prepare(
            "UPDATE vendor_certificates SET certificate_der = ?1, not_after = ?2, live = 1, activated_at = ?3 WHERE id = ?4 AND certificate_der IS NULL",
          )
          .bind(certificateDer, notAfter, now, id),
        db.prepare("DELETE FROM vendor_upload_tokens"),
      ]),
    ).pipe(Effect.map((results) => (results[1]?.meta.changes ?? 0) > 0));

  const tokenCreate = (tokenHash: string, expiresAt: number) =>
    run(() =>
      db.prepare("INSERT INTO vendor_upload_tokens (token_hash, expires_at) VALUES (?1, ?2)").bind(tokenHash, expiresAt).run(),
    ).pipe(Effect.asVoid);

  const tokenValid = (tokenHash: string, now: number) =>
    run(() =>
      db
        .prepare("SELECT 1 AS ok FROM vendor_upload_tokens WHERE token_hash = ?1 AND expires_at > ?2")
        .bind(tokenHash, now)
        .first<{ ok: number }>(),
    ).pipe(Effect.map((row) => row !== null));

  const tokensDeleteExpired = (now: number) =>
    run(() => db.prepare("DELETE FROM vendor_upload_tokens WHERE expires_at <= ?1").bind(now).run()).pipe(Effect.asVoid);

  return { live, pending, createPending, activate, tokenCreate, tokenValid, tokensDeleteExpired } as const;
});

export class VendorStore extends Context.Service<VendorStore, Effect.Success<typeof make>>()(
  "mattrax/services/VendorStore",
) {
  static readonly layer = Layer.effect(VendorStore, make);
}
// --- Services accounts -------------------------------------------------------

const HOUR = 60 * 60;
const DAY = 24 * HOUR;

/** Login code caps, counted over `account_login_codes`. Windows are rolling. */
export const LOGIN_CODE_CAPS = {
  perRecipientAndPrefixHour: 5,
  perRecipientAndPrefixDay: 10,
  perRecipientDay: 100,
  perPrefixDay: 30,
  totalDay: 1000,
} as const;

/** Wrong login code attempts allowed in a rolling day. */
export const LOGIN_ATTEMPT_CAPS = {
  perRecipientAndPrefix: 20,
  perRecipient: 200,
} as const;

/** A code is dead after this many wrong attempts. */
export const LOGIN_CODE_MAX_ATTEMPTS = 5;

export interface Account {
  readonly id: string;
  readonly email: string;
}

export interface NewLoginCode {
  readonly id: string;
  readonly email: string;
  readonly ipPrefix: string;
  readonly codeHash: string;
  readonly expiresAt: number;
}

// ?2 is the email and ?3 the IP prefix; ?5 is now.
const LOGIN_CODE_CAP_FILTERS: { where: string; window: number; limit: number }[] = [
  { where: "email = ?2 AND ip_prefix = ?3", window: HOUR, limit: LOGIN_CODE_CAPS.perRecipientAndPrefixHour },
  { where: "email = ?2 AND ip_prefix = ?3", window: DAY, limit: LOGIN_CODE_CAPS.perRecipientAndPrefixDay },
  { where: "email = ?2", window: DAY, limit: LOGIN_CODE_CAPS.perRecipientDay },
  { where: "ip_prefix = ?3", window: DAY, limit: LOGIN_CODE_CAPS.perPrefixDay },
  { where: "1 = 1", window: DAY, limit: LOGIN_CODE_CAPS.totalDay },
];

// Correlated with the code row being updated; ?4 is the start of the day.
const ATTEMPT_CAPS_OK = `
  (SELECT coalesce(sum(o.attempts), 0) FROM account_login_codes o
     WHERE o.email = account_login_codes.email AND o.ip_prefix = account_login_codes.ip_prefix AND o.created_at > ?4)
    < ${LOGIN_ATTEMPT_CAPS.perRecipientAndPrefix}
  AND (SELECT coalesce(sum(o.attempts), 0) FROM account_login_codes o
     WHERE o.email = account_login_codes.email AND o.created_at > ?4)
    < ${LOGIN_ATTEMPT_CAPS.perRecipient}`;

const makeAccounts = Effect.gen(function* () {
  const db = yield* Database;
  const run = <A>(query: () => Promise<A>) => Effect.orDie(Effect.tryPromise(query));

  /**
   * Store a login code unless a cap is full, in one statement so concurrent
   * requests cannot overshoot. Returns false when a cap is full.
   */
  const createLoginCode = (code: NewLoginCode, now: number) => {
    const caps = LOGIN_CODE_CAP_FILTERS.map(
      ({ where, window, limit }) =>
        `(SELECT count(*) FROM account_login_codes WHERE ${where} AND created_at > ?5 - ${window}) < ${limit}`,
    ).join(" AND ");
    return run(() =>
      db
        .prepare(
          `INSERT INTO account_login_codes (id, email, ip_prefix, code_hash, created_at, expires_at)
           SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE ${caps}`,
        )
        .bind(code.id, code.email, code.ipPrefix, code.codeHash, now, code.expiresAt)
        .run(),
    ).pipe(Effect.map((result) => result.meta.changes > 0));
  };

  /** Seconds until every full login code cap has room again. */
  const loginCodeRetryAfter = (email: string, ipPrefix: string, now: number) =>
    Effect.forEach(LOGIN_CODE_CAP_FILTERS, ({ where, window, limit }) =>
      // The limit-th newest code in the window; the cap has room once it leaves.
      run(() =>
        db
          .prepare(
            `SELECT created_at FROM account_login_codes WHERE ${where} AND created_at > ?5 - ${window}
             ORDER BY created_at DESC LIMIT 1 OFFSET ${limit - 1}`,
          )
          .bind(null, email, ipPrefix, null, now)
          .first<{ created_at: number }>(),
      ).pipe(Effect.map((row) => (row ? row.created_at + window - now : 0))),
    ).pipe(Effect.map((waits) => Math.max(1, ...waits)));

  /** For a code that was stored but never sent, so it counts against nothing. */
  const deleteLoginCode = (id: string) =>
    run(() => db.prepare("DELETE FROM account_login_codes WHERE id = ?1").bind(id).run()).pipe(Effect.asVoid);

  /** Use the code if it matches, is live and the attempt caps have room. Returns the email on success. */
  const consumeLoginCode = (id: string, codeHash: string, now: number) =>
    run(() =>
      db
        .prepare(
          `UPDATE account_login_codes SET consumed_at = ?3
           WHERE id = ?1 AND code_hash = ?2 AND consumed_at IS NULL AND expires_at > ?3
             AND attempts < ${LOGIN_CODE_MAX_ATTEMPTS} AND ${ATTEMPT_CAPS_OK}
           RETURNING email`,
        )
        .bind(id, codeHash, now, now - DAY)
        .first<{ email: string }>(),
    ).pipe(Effect.map((row) => row?.email ?? null));

  /** Count a wrong attempt. Returns false if the code is dead or the attempt caps are full. */
  const recordWrongAttempt = (id: string, now: number) =>
    run(() =>
      db
        .prepare(
          `UPDATE account_login_codes SET attempts = attempts + 1
           WHERE id = ?1 AND consumed_at IS NULL AND expires_at > ?3
             AND attempts < ${LOGIN_CODE_MAX_ATTEMPTS} AND ${ATTEMPT_CAPS_OK}`,
        )
        .bind(id, null, now, now - DAY)
        .run(),
    ).pipe(Effect.map((result) => result.meta.changes > 0));

  /**
   * When the attempt caps block a live code: seconds until the oldest counted
   * attempt leaves the window. Null when the code is dead, expired or unknown.
   */
  const attemptsRetryAfter = (id: string, now: number) =>
    run(() =>
      db
        .prepare(
          `SELECT
             (SELECT min(o.created_at) FROM account_login_codes o
                WHERE o.email = account_login_codes.email AND o.attempts > 0 AND o.created_at > ?3) AS oldest
           FROM account_login_codes
           WHERE id = ?1 AND consumed_at IS NULL AND expires_at > ?2
             AND attempts < ${LOGIN_CODE_MAX_ATTEMPTS} AND NOT (${ATTEMPT_CAPS_OK.replaceAll("?4", "?3")})`,
        )
        .bind(id, now, now - DAY)
        .first<{ oldest: number | null }>(),
    ).pipe(Effect.map((row) => (row ? Math.max(1, (row.oldest ?? now) + DAY - now) : null)));

  /** The account for a verified email, created on first login. */
  const ensureAccount = (id: string, email: string, now: number) =>
    run(() =>
      db
        .prepare(
          `INSERT INTO accounts (id, email, created_at) VALUES (?1, ?2, ?3)
           ON CONFLICT (email) DO UPDATE SET email = excluded.email
           RETURNING id, email`,
        )
        .bind(id, email, now)
        .first<Account>(),
    ).pipe(
      Effect.flatMap((row) => (row ? Effect.succeed(row) : Effect.die(new Error("failed to create account")))),
    );

  const createSession = (tokenHash: string, accountId: string, now: number, expiresAt: number) =>
    run(() =>
      db
        .prepare("INSERT INTO account_sessions (token_hash, account_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)")
        .bind(tokenHash, accountId, now, expiresAt)
        .run(),
    ).pipe(Effect.asVoid);

  const sessionAccount = (tokenHash: string, now: number) =>
    run(() =>
      db
        .prepare(
          `SELECT a.id, a.email, s.expires_at FROM account_sessions s JOIN accounts a ON a.id = s.account_id
           WHERE s.token_hash = ?1 AND s.expires_at > ?2`,
        )
        .bind(tokenHash, now)
        .first<Account & { expires_at: number }>(),
    ).pipe(Effect.map((row) => (row ? { id: row.id, email: row.email, expiresAt: row.expires_at } : null)));

  const deleteSession = (tokenHash: string) =>
    run(() => db.prepare("DELETE FROM account_sessions WHERE token_hash = ?1").bind(tokenHash).run()).pipe(Effect.asVoid);

  /**
   * Expired sessions go at once. Login codes stay for a day after they are
   * created, because the caps and the email quota check count them.
   */
  const deleteExpired = (now: number) =>
    run(() =>
      db.batch([
        db.prepare("DELETE FROM account_sessions WHERE expires_at <= ?1").bind(now),
        db.prepare("DELETE FROM account_login_codes WHERE expires_at <= ?1 AND created_at <= ?2").bind(now, now - DAY),
      ]),
    ).pipe(Effect.asVoid);

  return {
    createLoginCode,
    loginCodeRetryAfter,
    deleteLoginCode,
    consumeLoginCode,
    recordWrongAttempt,
    attemptsRetryAfter,
    ensureAccount,
    createSession,
    sessionAccount,
    deleteSession,
    deleteExpired,
  } as const;
});

export class AccountStore extends Context.Service<AccountStore, Effect.Success<typeof makeAccounts>>()(
  "mattrax/services/AccountStore",
) {
  static readonly layer = Layer.effect(AccountStore, makeAccounts);
}

// --- Audit log -----------------------------------------------------------------

export interface EmailAuditEvent {
  readonly id: string;
  readonly actor: string;
  readonly event: string;
  readonly recipient: string;
  readonly outcome: string | null;
  readonly metadata: Record<string, string | number | boolean | null>;
}

export interface AuditEvent {
  readonly id: string;
  readonly actor: string;
  readonly event: string;
  readonly accountId?: string | null;
  readonly linkId?: string | null;
  readonly recipient?: string | null;
  readonly outcome?: string | null;
  readonly metadata?: Record<string, string | number | boolean | null>;
}

/** A tenant write's audit event, reserved before the work so caps and retries are exact. */
export interface Reservation {
  readonly id: string;
  readonly linkId: string;
  readonly requestId: string;
  readonly bodySha256: string;
  readonly actor: string;
  readonly event: string;
  readonly recipient: string | null;
  readonly metadata: Record<string, string | number | boolean | null>;
}

/**
 * One cap over the last day of audit events. `where` may use ?3 (the link
 * ID), ?5 (the event) and ?8 (the recipient).
 */
export interface CapFilter {
  readonly where: string;
  readonly limit: number;
}

export interface RequestEvent {
  readonly id: string;
  readonly state: "pending" | "done";
  readonly reserved_at: number | null;
  readonly body_sha256: string | null;
  readonly outcome: string | null;
}

/** Email audit events are kept for 90 days, other events for 2 years. */
export const EMAIL_AUDIT_RETENTION_SECONDS = 90 * DAY;
export const AUDIT_RETENTION_SECONDS = 730 * DAY;

const makeAudit = Effect.gen(function* () {
  const db = yield* Database;
  const run = <A>(query: () => Promise<A>) => Effect.orDie(Effect.tryPromise(query));

  const recordEmail = (event: EmailAuditEvent, now: number) =>
    run(() =>
      db
        .prepare(
          `INSERT INTO audit_events (id, occurred_at, actor, event, outcome, recipient, metadata)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)`,
        )
        .bind(event.id, now, event.actor, event.event, event.outcome, event.recipient, JSON.stringify(event.metadata))
        .run(),
    ).pipe(Effect.asVoid);

  /** Record a finished event, such as `link_activated`. */
  const record = (event: AuditEvent, now: number) =>
    run(() =>
      db
        .prepare(
          `INSERT INTO audit_events (id, occurred_at, account_id, tenant_link_id, actor, event, outcome, recipient, metadata)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)`,
        )
        .bind(
          event.id,
          now,
          event.accountId ?? null,
          event.linkId ?? null,
          event.actor,
          event.event,
          event.outcome ?? null,
          event.recipient ?? null,
          JSON.stringify(event.metadata ?? {}),
        )
        .run(),
    ).pipe(Effect.asVoid);

  /** The event a tenant's earlier request with this ID reserved or finished. */
  const findRequest = (linkId: string, requestId: string) =>
    run(() =>
      db
        .prepare(
          `SELECT id, state, reserved_at, body_sha256, outcome FROM audit_events
           WHERE tenant_link_id = ?1 AND request_id = ?2`,
        )
        .bind(linkId, requestId)
        .first<RequestEvent>(),
    );

  const reservationArgs = (reservation: Reservation, now: number) => [
    reservation.id,
    now,
    reservation.linkId,
    reservation.actor,
    reservation.event,
    reservation.requestId,
    reservation.bodySha256,
    reservation.recipient,
    JSON.stringify(reservation.metadata),
    now - DAY,
  ];

  /**
   * Reserve a pending event unless a cap is full or the request ID is taken,
   * in one statement, so concurrent requests cannot overshoot a cap. The
   * conflict target repeats the partial index's condition, and the SELECT
   * keeps a WHERE clause so SQLite does not read ON CONFLICT as part of it.
   */
  const reserve = (reservation: Reservation, caps: readonly [CapFilter, ...CapFilter[]], now: number) => {
    const where = caps
      .map(({ where, limit }) => `(SELECT count(*) FROM audit_events WHERE ${where} AND occurred_at > ?10) < ${limit}`)
      .join(" AND ");
    return run(() =>
      db
        .prepare(
          `INSERT INTO audit_events (id, occurred_at, tenant_link_id, actor, event, state, reserved_at, request_id,
             body_sha256, recipient, metadata)
           SELECT ?1, ?2, ?3, ?4, ?5, 'pending', ?2, ?6, ?7, ?8, ?9 WHERE ${where}
           ON CONFLICT (tenant_link_id, request_id) WHERE request_id IS NOT NULL DO NOTHING`,
        )
        .bind(...reservationArgs(reservation, now))
        .run(),
    ).pipe(Effect.map((result) => result.meta.changes > 0));
  };

  /** Seconds until every full cap has room again. */
  const capRetryAfter = (reservation: Reservation, caps: readonly CapFilter[], now: number) =>
    Effect.forEach(caps, ({ where, limit }) =>
      run(() =>
        db
          .prepare(
            `SELECT occurred_at FROM audit_events WHERE ${where} AND occurred_at > ?10
             ORDER BY occurred_at DESC LIMIT 1 OFFSET ${limit - 1}`,
          )
          .bind(...reservationArgs(reservation, now))
          .first<{ occurred_at: number }>(),
      ).pipe(Effect.map((row) => (row ? row.occurred_at + DAY - now : 0))),
    ).pipe(Effect.map((waits) => Math.max(1, ...waits)));

  /** Take over a stale reservation, only if nobody else has since. */
  const takeOver = (id: string, reservedAt: number, now: number) =>
    run(() =>
      db
        .prepare("UPDATE audit_events SET reserved_at = ?3 WHERE id = ?1 AND state = 'pending' AND reserved_at = ?2")
        .bind(id, reservedAt, now)
        .run(),
    ).pipe(Effect.map((result) => result.meta.changes > 0));

  const complete = (id: string, outcome: string) =>
    run(() =>
      db
        .prepare("UPDATE audit_events SET state = 'done', reserved_at = NULL, outcome = ?2 WHERE id = ?1")
        .bind(id, outcome)
        .run(),
    ).pipe(Effect.asVoid);

  /** Failed work leaves nothing behind, so the retry can reserve again. */
  const release = (id: string) =>
    run(() => db.prepare("DELETE FROM audit_events WHERE id = ?1 AND state = 'pending'").bind(id).run()).pipe(Effect.asVoid);
  /**
   * Every email sent since `since`: email audit events (including reserved
   * ones, which are being sent) and Services login codes.
   */
  const emailsSentSince = (since: number) =>
    run(() =>
      db
        .prepare(
          `SELECT
             (SELECT count(*) FROM audit_events WHERE occurred_at > ?1 AND recipient IS NOT NULL)
           + (SELECT count(*) FROM account_login_codes WHERE created_at > ?1) AS total`,
        )
        .bind(since)
        .first<{ total: number }>(),
    ).pipe(Effect.map((row) => row?.total ?? 0));

  const latestEventAt = (event: string) =>
    run(() =>
      db
        .prepare(`SELECT MAX(occurred_at) AS occurred_at FROM audit_events WHERE event = ?1`)
        .bind(event)
        .first<{ occurred_at: number | null }>(),
    ).pipe(Effect.map((row) => row?.occurred_at ?? null));

  const deleteOld = (now: number) =>
    run(() =>
      db
        .prepare(
          `DELETE FROM audit_events WHERE state = 'done' AND (
             (recipient IS NOT NULL AND occurred_at <= ?1) OR occurred_at <= ?2)`,
        )
        .bind(now - EMAIL_AUDIT_RETENTION_SECONDS, now - AUDIT_RETENTION_SECONDS)
        .run(),
    ).pipe(Effect.asVoid);

  return { recordEmail, record, findRequest, reserve, capRetryAfter, takeOver, complete, release, emailsSentSince, latestEventAt, deleteOld } as const;
});

export class AuditStore extends Context.Service<AuditStore, Effect.Success<typeof makeAudit>>()(
  "mattrax/services/AuditStore",
) {
  static readonly layer = Layer.effect(AuditStore, makeAudit);
}