/** D1 persistence for the vendor certificate and its renewal upload tokens. */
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
function blob(value: unknown): Uint8Array<ArrayBuffer> {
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