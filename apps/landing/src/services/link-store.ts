/** D1 persistence for tenant links. Every state change is one conditional statement. */
import { Context, Effect, Layer } from "effect";
import { blob, Database } from "./store";

const DAY = 24 * 60 * 60;

/** Pending self-hosted link caps, counted over `tenant_links` in a rolling day. */
export const PENDING_LINK_CAPS = { perPrefixDay: 20, totalDay: 2000 } as const;
/** A pending link expires after this many wrong user codes. */
export const USER_CODE_MAX_ATTEMPTS = 5;

export type LinkKind = "self_hosted" | "hosted";
export type LinkStatus = "pending" | "active" | "revoked";

export interface TenantLink {
  readonly id: string;
  readonly kind: LinkKind;
  readonly accountId: string | null;
  readonly stripeCustomerId: string | null;
  readonly localTenantId: string;
  readonly tenantName: string;
  readonly serverOrigin: string;
  readonly serverVersion: string | null;
  readonly publicKey: Uint8Array<ArrayBuffer>;
  readonly previousPublicKey: Uint8Array<ArrayBuffer> | null;
  readonly status: LinkStatus;
  readonly userCodeHash: string | null;
  readonly userCodeAttempts: number;
  readonly expiresAt: number | null;
  readonly rekeyCodeHash: string | null;
  readonly rekeyCodeExpiresAt: number | null;
  readonly checkoutSessionId: string | null;
  readonly stripeSubscriptionId: string | null;
  readonly stripeStatus: string | null;
  readonly stripeCheckedAt: number | null;
  readonly createdAt: number;
}

export interface NewPendingLink {
  readonly id: string;
  readonly localTenantId: string;
  readonly tenantName: string;
  readonly serverOrigin: string;
  readonly serverVersion: string;
  readonly publicKey: Uint8Array<ArrayBuffer>;
  readonly userCodeHash: string;
  readonly expiresAt: number;
  readonly ipPrefix: string;
}

export interface NewHostedLink {
  readonly id: string;
  readonly localTenantId: string;
  readonly tenantName: string;
  readonly serverOrigin: string;
  readonly serverVersion: string;
  readonly publicKey: Uint8Array<ArrayBuffer>;
}

export interface BillingAccount {
  readonly id: string;
  readonly email: string;
  readonly stripeCustomerId: string | null;
}

interface TenantLinkRow {
  readonly id: string;
  readonly kind: LinkKind;
  readonly account_id: string | null;
  readonly stripe_customer_id: string | null;
  readonly local_tenant_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly server_version: string | null;
  readonly public_key: unknown;
  readonly previous_public_key: unknown;
  readonly status: LinkStatus;
  readonly user_code_hash: string | null;
  readonly user_code_attempts: number;
  readonly expires_at: number | null;
  readonly rekey_code_hash: string | null;
  readonly rekey_code_expires_at: number | null;
  readonly checkout_session_id: string | null;
  readonly stripe_subscription_id: string | null;
  readonly stripe_status: string | null;
  readonly stripe_checked_at: number | null;
  readonly created_at: number;
}

const fromRow = (row: TenantLinkRow): TenantLink => ({
  id: row.id,
  kind: row.kind,
  accountId: row.account_id,
  stripeCustomerId: row.stripe_customer_id,
  localTenantId: row.local_tenant_id,
  tenantName: row.tenant_name,
  serverOrigin: row.server_origin,
  serverVersion: row.server_version,
  publicKey: blob(row.public_key),
  previousPublicKey: row.previous_public_key === null ? null : blob(row.previous_public_key),
  status: row.status,
  userCodeHash: row.user_code_hash,
  userCodeAttempts: row.user_code_attempts,
  expiresAt: row.expires_at,
  rekeyCodeHash: row.rekey_code_hash,
  rekeyCodeExpiresAt: row.rekey_code_expires_at,
  checkoutSessionId: row.checkout_session_id,
  stripeSubscriptionId: row.stripe_subscription_id,
  stripeStatus: row.stripe_status,
  stripeCheckedAt: row.stripe_checked_at,
  createdAt: row.created_at,
});

// ?1 is the IP prefix and ?2 the start of the window.
const PENDING_CAP_FILTERS = [
  { where: "kind = 'self_hosted' AND created_ip_prefix = ?1", limit: PENDING_LINK_CAPS.perPrefixDay },
  { where: "kind = 'self_hosted'", limit: PENDING_LINK_CAPS.totalDay },
];

const make = Effect.gen(function* () {
  const db = yield* Database;
  const run = <A>(query: () => Promise<A>) => Effect.orDie(Effect.tryPromise(query));
  const changed = (sql: string, ...args: unknown[]) =>
    run(() => db.prepare(sql).bind(...args).run()).pipe(Effect.map((result) => result.meta.changes > 0));

  const get = (id: string) =>
    run(() => db.prepare("SELECT * FROM tenant_links WHERE id = ?1").bind(id).first<TenantLinkRow>()).pipe(
      Effect.map((row) => (row ? fromRow(row) : null)),
    );

  const getHosted = (id: string) =>
    run(() =>
      db.prepare("SELECT * FROM tenant_links WHERE id = ?1 AND kind = 'hosted'").bind(id).first<TenantLinkRow>(),
    ).pipe(Effect.map((row) => (row ? fromRow(row) : null)));

  const getByPublicKey = (publicKey: Uint8Array<ArrayBuffer>) =>
    run(() =>
      db.prepare("SELECT * FROM tenant_links WHERE public_key = ?1").bind(publicKey).first<TenantLinkRow>(),
    ).pipe(Effect.map((row) => (row ? fromRow(row) : null)));

  /** Insert an active hosted link unless the key is already taken. */
  const createHosted = (link: NewHostedLink, now: number) =>
    changed(
      `INSERT INTO tenant_links (id, kind, local_tenant_id, tenant_name, server_origin, server_version, public_key,
         status, created_ip_prefix, created_at)
       VALUES (?1, 'hosted', ?2, ?3, ?4, ?5, ?6, 'active', 'platform', ?7)
       ON CONFLICT(public_key) DO NOTHING`,
      link.id,
      link.localTenantId,
      link.tenantName,
      link.serverOrigin,
      link.serverVersion,
      link.publicKey,
      now,
    );

  /** Insert a pending self-hosted link unless a cap is full, in one statement. */
  const createPending = (link: NewPendingLink, now: number) => {
    const caps = PENDING_CAP_FILTERS.map(
      ({ where, limit }) => `(SELECT count(*) FROM tenant_links WHERE ${where} AND created_at > ?2) < ${limit}`,
    ).join(" AND ");
    return changed(
      `INSERT INTO tenant_links (id, kind, local_tenant_id, tenant_name, server_origin, server_version, public_key,
         status, user_code_hash, expires_at, created_ip_prefix, created_at)
       SELECT ?3, 'self_hosted', ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?10, ?1, ?11 WHERE ${caps}`,
      link.ipPrefix,
      now - DAY,
      link.id,
      link.localTenantId,
      link.tenantName,
      link.serverOrigin,
      link.serverVersion,
      link.publicKey,
      link.userCodeHash,
      link.expiresAt,
      now,
    );
  };

  /** Seconds until every full pending-link cap has room again. */
  const pendingRetryAfter = (ipPrefix: string, now: number) =>
    Effect.forEach(PENDING_CAP_FILTERS, ({ where, limit }) =>
      run(() =>
        db
          .prepare(
            `SELECT created_at FROM tenant_links WHERE ${where} AND created_at > ?2
             ORDER BY created_at DESC LIMIT 1 OFFSET ${limit - 1}`,
          )
          .bind(ipPrefix, now - DAY)
          .first<{ created_at: number }>(),
      ).pipe(Effect.map((row) => (row ? row.created_at + DAY - now : 0))),
    ).pipe(Effect.map((waits) => Math.max(1, ...waits)));

  /** A repeated create for an unapproved pending link: new user code, attempts reset. */
  const resetUserCode = (id: string, codeHash: string, now: number) =>
    changed(
      `UPDATE tenant_links SET user_code_hash = ?2, user_code_attempts = 0
       WHERE id = ?1 AND kind = 'self_hosted' AND status = 'pending' AND account_id IS NULL AND expires_at > ?3`,
      id,
      codeHash,
      now,
    );

  /** Approve with the right user code; the link then expires an hour after approval. */
  const approve = (id: string, accountId: string, codeHash: string, now: number, expiresAt: number) =>
    changed(
      `UPDATE tenant_links SET account_id = ?2, user_code_hash = NULL, user_code_attempts = 0, expires_at = ?5
       WHERE id = ?1 AND kind = 'self_hosted' AND status = 'pending' AND account_id IS NULL
         AND user_code_hash = ?3 AND user_code_attempts < ${USER_CODE_MAX_ATTEMPTS} AND expires_at > ?4`,
      id,
      accountId,
      codeHash,
      now,
      expiresAt,
    );

  /** Count a wrong user code. The fifth expires the link at once. */
  const recordWrongCode = (id: string, now: number) =>
    changed(
      `UPDATE tenant_links SET user_code_attempts = user_code_attempts + 1,
         expires_at = CASE WHEN user_code_attempts + 1 >= ${USER_CODE_MAX_ATTEMPTS} THEN ?2 ELSE expires_at END
       WHERE id = ?1 AND kind = 'self_hosted' AND status = 'pending' AND account_id IS NULL AND expires_at > ?2`,
      id,
      now,
    );

  /** Deny an unapproved link with its code, or an approved one from its account. */
  const deny = (id: string, now: number, by: { codeHash: string } | { accountId: string }) =>
    "codeHash" in by
      ? changed(
          `UPDATE tenant_links SET expires_at = ?2, user_code_hash = NULL
           WHERE id = ?1 AND kind = 'self_hosted' AND status = 'pending' AND account_id IS NULL
             AND user_code_hash = ?3 AND user_code_attempts < ${USER_CODE_MAX_ATTEMPTS} AND expires_at > ?2`,
          id,
          now,
          by.codeHash,
        )
      : changed(
          `UPDATE tenant_links SET expires_at = ?2
           WHERE id = ?1 AND kind = 'self_hosted' AND status = 'pending' AND account_id = ?3 AND expires_at > ?2`,
          id,
          now,
          by.accountId,
        );

  /** Store a new Checkout session only if the stored one is still `expected`. */
  const setCheckoutSession = (id: string, expected: string | null, sessionId: string) =>
    changed(
      "UPDATE tenant_links SET checkout_session_id = ?3 WHERE id = ?1 AND checkout_session_id IS ?2",
      id,
      expected,
      sessionId,
    );

  /**
   * Activate from a completed Checkout session, storing its subscription.
   * Matches only the session the link stored, so whichever of the return page
   * and the webhook comes second changes nothing.
   */
  const activate = (id: string, sessionId: string, subscriptionId: string, status: string) =>
    changed(
      `UPDATE tenant_links SET status = 'active', checkout_session_id = NULL, user_code_hash = NULL, expires_at = NULL,
         stripe_subscription_id = ?3, stripe_status = ?4
       WHERE id = ?1 AND checkout_session_id = ?2
         AND ((kind = 'hosted' AND status = 'active')
           OR (kind = 'self_hosted' AND status IN ('pending', 'active') AND account_id IS NOT NULL))`,
      id,
      sessionId,
      subscriptionId,
      status,
    );

  /** Drop a Checkout session that completed without being used, such as a cancelled duplicate. */
  const clearCheckoutSession = (id: string, sessionId: string) =>
    changed("UPDATE tenant_links SET checkout_session_id = NULL WHERE id = ?1 AND checkout_session_id = ?2", id, sessionId);

  /** Replace the link's subscription, only if it is still `expected`. */
  const setSubscription = (id: string, expected: string | null, subscriptionId: string, status: string) =>
    changed(
      `UPDATE tenant_links SET stripe_subscription_id = ?3, stripe_status = ?4
       WHERE id = ?1 AND stripe_subscription_id IS ?2`,
      id,
      expected,
      subscriptionId,
      status,
    );

  /** Cache the status of the link's current subscription. */
  const setStripeStatus = (id: string, subscriptionId: string, status: string) =>
    changed(
      "UPDATE tenant_links SET stripe_status = ?3 WHERE id = ?1 AND stripe_subscription_id = ?2",
      id,
      subscriptionId,
      status,
    );

  /** Claim the once-a-minute Stripe refetch before a billing refusal. */
  const claimStripeCheck = (id: string, now: number, interval: number) =>
    changed(
      `UPDATE tenant_links SET stripe_checked_at = ?2
       WHERE id = ?1 AND (stripe_checked_at IS NULL OR stripe_checked_at <= ?3)`,
      id,
      now,
      now - interval,
    );

  /** Store a hosted link's Stripe customer unless one is already stored. */
  const setHostedCustomer = (id: string, customerId: string) =>
    changed(
      "UPDATE tenant_links SET stripe_customer_id = ?2 WHERE id = ?1 AND kind = 'hosted' AND stripe_customer_id IS NULL",
      id,
      customerId,
    );

  const setServerVersion = (id: string, version: string) =>
    changed(
      "UPDATE tenant_links SET server_version = ?2 WHERE id = ?1 AND server_version IS NOT ?2",
      id,
      version,
    ).pipe(Effect.asVoid);

  const setRekeyCode = (id: string, accountId: string, codeHash: string, expiresAt: number) =>
    changed(
      `UPDATE tenant_links SET rekey_code_hash = ?3, rekey_code_expires_at = ?4
       WHERE id = ?1 AND kind = 'self_hosted' AND status = 'active' AND account_id = ?2`,
      id,
      accountId,
      codeHash,
      expiresAt,
    );

  /** Swap the link's key in one step if the re-key code is right and unexpired. The code works once. */
  const swapKey = (
    id: string,
    input: {
      readonly publicKey: Uint8Array<ArrayBuffer>;
      readonly codeHash: string;
      readonly serverOrigin: string;
      readonly localTenantId: string;
      readonly serverVersion: string | null;
    },
    now: number,
  ) =>
    changed(
      `UPDATE tenant_links SET public_key = ?2, previous_public_key = public_key, rekey_code_hash = NULL,
         rekey_code_expires_at = NULL, server_origin = ?4, local_tenant_id = ?5,
         server_version = coalesce(?6, server_version)
       WHERE id = ?1 AND kind = 'self_hosted' AND status = 'active' AND rekey_code_hash = ?3 AND rekey_code_expires_at > ?7`,
      id,
      input.publicKey,
      input.codeHash,
      input.serverOrigin,
      input.localTenantId,
      input.serverVersion,
      now,
    );

  /** Swap a hosted link's key in one step if its current key is still `expectedPublicKey`. */
  const swapHostedKey = (
    id: string,
    expectedPublicKey: Uint8Array<ArrayBuffer>,
    publicKey: Uint8Array<ArrayBuffer>,
    serverVersion: string | null,
  ) =>
    changed(
      `UPDATE tenant_links SET public_key = ?3, previous_public_key = public_key,
         server_version = coalesce(?4, server_version)
       WHERE id = ?1 AND kind = 'hosted' AND status = 'active' AND public_key = ?2`,
      id,
      expectedPublicKey,
      publicKey,
      serverVersion,
    );

  const revoke = (id: string) =>
    changed(
      `UPDATE tenant_links SET status = 'revoked', rekey_code_hash = NULL, rekey_code_expires_at = NULL
       WHERE id = ?1 AND status = 'active'`,
      id,
    );

  /** An account's tenants, leaving out pending links that expired. */
  const listForAccount = (accountId: string, now: number) =>
    run(() =>
      db
        .prepare(
          `SELECT * FROM tenant_links WHERE account_id = ?1 AND kind = 'self_hosted'
             AND (status != 'pending' OR expires_at > ?2)
           ORDER BY created_at DESC, id`,
        )
        .bind(accountId, now)
        .all<TenantLinkRow>(),
    ).pipe(Effect.map((result) => result.results.map(fromRow)));

  /** Pending links go 24 hours after expiry, so a late Checkout completion still finds them. */
  const deleteExpired = (now: number) =>
    run(() =>
      db.batch([
        db.prepare("DELETE FROM tenant_links WHERE status = 'pending' AND expires_at <= ?1").bind(now - DAY),
        db
          .prepare(
            "UPDATE tenant_links SET rekey_code_hash = NULL, rekey_code_expires_at = NULL WHERE rekey_code_expires_at <= ?1",
          )
          .bind(now),
      ]),
    ).pipe(Effect.asVoid);

  const billingAccount = (id: string) =>
    run(() =>
      db
        .prepare("SELECT id, email, stripe_customer_id FROM accounts WHERE id = ?1")
        .bind(id)
        .first<{ id: string; email: string; stripe_customer_id: string | null }>(),
    ).pipe(
      Effect.map((row): BillingAccount | null =>
        row ? { id: row.id, email: row.email, stripeCustomerId: row.stripe_customer_id } : null,
      ),
    );

  /** Store the account's Stripe customer unless one is already stored. */
  const setAccountCustomer = (id: string, customerId: string) =>
    changed("UPDATE accounts SET stripe_customer_id = ?2 WHERE id = ?1 AND stripe_customer_id IS NULL", id, customerId);

  return {
    get,
    getHosted,
    getByPublicKey,
    createPending,
    createHosted,
    pendingRetryAfter,
    resetUserCode,
    approve,
    recordWrongCode,
    deny,
    setCheckoutSession,
    activate,
    clearCheckoutSession,
    setSubscription,
    setStripeStatus,
    claimStripeCheck,
    setHostedCustomer,
    setServerVersion,
    setRekeyCode,
    swapKey,
    swapHostedKey,
    revoke,
    listForAccount,
    deleteExpired,
    billingAccount,
    setAccountCustomer,
  } as const;
});

export class LinkStore extends Context.Service<LinkStore, Effect.Success<typeof make>>()("mattrax/services/LinkStore") {
  static readonly layer = Layer.effect(LinkStore, make);
}