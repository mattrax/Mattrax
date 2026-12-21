/**
 * Self-hosted tenant links: creation by a server, approval by a Services
 * account, re-keying, and the account's tenant pages. Every state change is
 * one conditional statement; no row changed means someone else got there first.
 */
import { Effect } from "effect";
import { requireAccount } from "./accounts";
import { billingHeader, checkoutUrl, isLive, resolveExpiredLink, revokeLink, setBillingHeader, syncSubscription } from "./billing";
import {
  bytesEqual,
  codeHash,
  codeInvalid,
  conflict,
  forbidden,
  HOUR,
  invalidRequest,
  linkNotActive,
  linkNotFound,
  linkRevoked,
  newId,
  newRekeyCode,
  newUserCode,
  normaliseOrigin,
  normaliseTenantName,
  nowSeconds,
  publicKeyFrom,
  rateLimited,
  requestIpPrefix,
  servicesUnavailable,
  validLocalTenantId,
} from "./common";
import { LinkStore } from './link-store';
import type { TenantLink } from './link-store';
import { AUTHORIZE_PAGE_PATH, tenantPagePath } from "./paths";
import { BurstLimit, ServicesConfig } from "./platform";
import { sendWorkerEmail } from "./email";
import { keyFingerprint } from "./signing";
import { authenticateNewKey } from "./signed";
import { AuditStore } from "./store";
import { renderEmail } from "./email-layout";
import { Stripe } from "./stripe";

/** A pending link expires an hour after it is created, and again an hour after approval. */
export const PENDING_LINK_TTL_SECONDS = HOUR;
export const REKEY_CODE_TTL_SECONDS = HOUR;

const publicUrl = Effect.gen(function* () {
  return (yield* ServicesConfig).publicUrl.replace(/\/+$/, "");
});

const audit = (event: string, link: { id: string } | null, actor: string, metadata: Record<string, string | null> = {}, accountId: string | null = null) =>
  Effect.gen(function* () {
    const store = yield* AuditStore;
    yield* store.record({ id: newId("ae"), actor, event, linkId: link?.id ?? null, accountId, metadata }, yield* nowSeconds);
  });

const burst = (name: string) =>
  Effect.gen(function* () {
    const limiter = yield* BurstLimit;
    if (!(yield* limiter.allow(`${name}:${yield* requestIpPrefix}`))) {
      return yield* rateLimited(60, "Too many requests. Try again in a minute.");
    }
  });

export interface CreateLinkInput {
  readonly public_key: string;
  readonly local_tenant_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly server_version: string;
}

/** `POST /tenant-links`: a pending link, or the same one again for the same key. */
export const createLink = Effect.fn("links.create")(function* (input: CreateLinkInput) {
  const links = yield* LinkStore;
  yield* burst("tenant-links");
  const publicKey = yield* publicKeyFrom(input.public_key);
  yield* authenticateNewKey(publicKey);
  const tenantName = normaliseTenantName(input.tenant_name);
  const origin = normaliseOrigin(input.server_origin);
  if (!tenantName) return yield* invalidRequest("tenant_name must be 1-64 printable characters.");
  if (!origin) return yield* invalidRequest("server_origin must be an http(s) origin.");
  if (!validLocalTenantId(input.local_tenant_id)) return yield* invalidRequest("local_tenant_id is invalid.");
  const now = yield* nowSeconds;
  const base = yield* publicUrl;
  const pending = (id: string, code: string, expiresAt: number) => ({
    link_id: id,
    authorize_url: `${base}${AUTHORIZE_PAGE_PATH}/${id}`,
    user_code: code,
    expires_at: expiresAt,
  });

  const existing = yield* links.getByPublicKey(publicKey);
  if (existing) {
    yield* setBillingHeader(existing);
    const inUse = () => conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key.");
    if (existing.kind !== "self_hosted" || existing.status === "revoked") return yield* inUse();
    if (existing.status === "active" || existing.accountId !== null) {
      return { link_id: existing.id, authorize_url: null, user_code: null, expires_at: existing.status === "active" ? null : existing.expiresAt };
    }
    const code = newUserCode();
    if (!(yield* links.resetUserCode(existing.id, yield* codeHash(existing.id, code), now))) return yield* inUse();
    const expiresAt = existing.expiresAt;
    if (expiresAt === null) return yield* inUse();
    return pending(existing.id, code, expiresAt);
  }

  const id = newId("tl");
  const code = newUserCode();
  const created = yield* links
    .createPending(
      {
        id,
        localTenantId: input.local_tenant_id,
        tenantName,
        serverOrigin: origin,
        serverVersion: input.server_version.slice(0, 64),
        publicKey,
        userCodeHash: yield* codeHash(id, code),
        expiresAt: now + PENDING_LINK_TTL_SECONDS,
        ipPrefix: yield* requestIpPrefix,
      },
      now,
    )
    .pipe(
      // Two concurrent creates with one key: the loser's insert hits the UNIQUE key.
      Effect.catchDefect(() => Effect.fail(conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key."))),
    );
  if (!created) {
    return yield* rateLimited(yield* links.pendingRetryAfter(yield* requestIpPrefix, now), "Too many tenant links created. Try again later.");
  }
  yield* setBillingHeader({ kind: "self_hosted", stripeStatus: null });
  yield* audit("link_created", { id }, `server:${id}`, { server_origin: origin });
  return pending(id, code, now + PENDING_LINK_TTL_SECONDS);
});

/** `GET /tenant-links/:id/summary`: only for pending links that have not expired. */
export const linkSummary = Effect.fn("links.summary")(function* (id: string) {
  const links = yield* LinkStore;
  const link = yield* links.get(id);
  const now = yield* nowSeconds;
  const expiresAt = link?.expiresAt ?? 0;
  if (!link || link.kind !== "self_hosted" || link.status !== "pending" || expiresAt <= now) {
    return yield* linkNotFound();
  }
  return {
    link_id: link.id,
    tenant_name: link.tenantName,
    server_origin: link.serverOrigin,
    fingerprint: yield* Effect.promise(() => keyFingerprint(link.publicKey)),
    expires_at: expiresAt,
    approved: link.accountId !== null,
  };
});

const selfHosted = (id: string) =>
  Effect.gen(function* () {
    const link = yield* (yield* LinkStore).get(id);
    return link && link.kind === "self_hosted" ? link : null;
  });

/** `POST /tenant-links/:id/approve`: approve with the user code, then go to Checkout. */
export const approveLink = Effect.fn("links.approve")(function* (id: string, input: { readonly user_code?: string | undefined }) {
  const links = yield* LinkStore;
  const session = yield* requireAccount;
  const account = yield* links.billingAccount(session.id);
  if (!account) return yield* forbidden("This account has no billing profile.");
  const now = yield* nowSeconds;
  const base = yield* publicUrl;
  const tenantPage = { checkout_url: `${base}${tenantPagePath(id)}` };

  let link = yield* selfHosted(id);
  if (!link) return yield* linkNotFound();
  if (link.status === "revoked") return yield* linkRevoked();
  if (link.status === "active") {
    if (link.accountId === account.id) return tenantPage;
    return yield* forbidden("Another account approved this tenant.");
  }
  if (link.accountId === null) {
    if ((link.expiresAt ?? 0) <= now) return yield* linkNotFound();
    if (!input.user_code) return yield* invalidRequest("Enter the code shown by mttx.");
    const hash = yield* codeHash(id, input.user_code);
    if (yield* links.approve(id, account.id, hash, now, now + PENDING_LINK_TTL_SECONDS)) {
      yield* audit("link_approved", { id }, `account:${account.id}`, {}, account.id);
    } else {
      // Only count the attempt if nobody approved it meanwhile.
      const counted = yield* links.recordWrongCode(id, now);
      const fresh = yield* selfHosted(id);
      if (counted || !fresh || fresh.accountId === null) return yield* codeInvalid();
    }
    const updated = yield* selfHosted(id);
    if (!updated) return yield* linkNotFound();
    link = updated;
  }
  if (link.accountId !== account.id) return yield* forbidden("Another account approved this tenant.");
  if (link.status === "active") return tenantPage;
  if ((link.expiresAt ?? 0) <= now) {
    if (yield* resolveExpiredLink(link)) return tenantPage;
    return yield* linkNotFound();
  }
  return { checkout_url: yield* checkoutUrl(link, account, { trial: true }) };
});

/** `POST /tenant-links/:id/deny`: expire a pending link at once. */
export const denyLink = Effect.fn("links.deny")(function* (id: string, input: { readonly user_code?: string | undefined }) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const session = yield* requireAccount;
  const now = yield* nowSeconds;
  const link = yield* selfHosted(id);
  if (!link || link.status !== "pending" || (link.expiresAt ?? 0) <= now) return yield* linkNotFound();
  if (link.accountId !== null) {
    if (link.accountId !== session.id) return yield* forbidden("Another account approved this tenant.");
    if (!(yield* links.deny(id, now, { accountId: session.id }))) return yield* linkNotFound();
    if (link.checkoutSessionId) {
      yield* stripe.expireCheckoutSession(link.checkoutSessionId).pipe(
        Effect.catchTag("StripeError", (error) => Effect.logError("Stripe: expiring a Checkout session failed", error.message)),
      );
    }
  } else {
    if (!input.user_code) return yield* invalidRequest("Enter the code shown by mttx.");
    if (!(yield* links.deny(id, now, { codeHash: yield* codeHash(id, input.user_code) }))) {
      yield* links.recordWrongCode(id, now);
      return yield* codeInvalid();
    }
  }
  yield* audit("link_denied", link, `account:${session.id}`, {}, session.id);
});

export interface RekeyInput {
  readonly public_key: string;
  readonly code: string;
  readonly server_origin: string;
  readonly local_tenant_id: string;
}

/** `POST /tenant-links/:id/rekey`: swap an active link's key with the owner's one-time code. */
export const rekeyLink = Effect.fn("links.rekey")(function* (id: string, input: RekeyInput) {
  const links = yield* LinkStore;
  yield* burst("tenant-links-rekey");
  const publicKey = yield* publicKeyFrom(input.public_key);
  const signed = yield* authenticateNewKey(publicKey);
  const origin = normaliseOrigin(input.server_origin);
  if (!origin) return yield* invalidRequest("server_origin must be an http(s) origin.");
  if (!validLocalTenantId(input.local_tenant_id)) return yield* invalidRequest("local_tenant_id is invalid.");
  const now = yield* nowSeconds;

  const link = yield* selfHosted(id);
  if (!link) return yield* linkNotFound();
  yield* setBillingHeader(link);
  if (link.status === "revoked") return yield* linkRevoked();
  if (link.status === "pending") return yield* linkNotActive();
  // An earlier attempt swapped the key and its response was lost.
  if (bytesEqual(link.publicKey, publicKey)) return { link_id: link.id };
  const other = yield* links.getByPublicKey(publicKey);
  if (other) return yield* conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key.");

  const swapped = yield* links.swapKey(
    id,
    { publicKey, codeHash: yield* codeHash(id, input.code), serverOrigin: origin, localTenantId: input.local_tenant_id, serverVersion: signed.serverVersion },
    now,
  );
  if (!swapped) {
    const fresh = yield* selfHosted(id);
    if (fresh && bytesEqual(fresh.publicKey, publicKey)) return { link_id: id };
    return yield* codeInvalid();
  }
  yield* audit("link_rekeyed", link, `server:${id}`, { old_origin: link.serverOrigin, new_origin: origin }, link.accountId);
  yield* emailRekeyNotice(link, origin);
  return { link_id: id };
});

/** Tell the owner, from our own address, that another server took over the link. */
const emailRekeyNotice = (link: TenantLink, newOrigin: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    if (!link.accountId) return;
    const owner = yield* links.billingAccount(link.accountId);
    if (!owner) return;
    const page = `${yield* publicUrl}${tenantPagePath(link.id)}`;
    yield* sendWorkerEmail("link_rekeyed", {
      to: owner.email,
      ...renderEmail({
        subject: "A Mattrax tenant moved to another server",
        preview: `${link.tenantName} is now linked from a different server.`,
        heading: "A tenant moved to another server",
        intro: [
          `${link.tenantName} is now linked to Mattrax Services from a different server.`,
          `Old server: ${link.serverOrigin}`,
          `New server: ${newOrigin}`,
        ],
        action: { label: "Review the link", url: page },
        body: ["If you did not do this, revoke the link at once from its page."],
        footer: ["You get this email because the tenant is linked to your Mattrax Services account."],
      }),
    }).pipe(Effect.catchTag("MailError", (error) => Effect.logError("Sending the re-key notice failed", error.cause)));
  });

const ownedLink = (id: string) =>
  Effect.gen(function* () {
    const session = yield* requireAccount;
    const link = yield* selfHosted(id);
    // Someone else's tenant looks the same as a missing one.
    if (!link || link.accountId !== session.id) return yield* linkNotFound();
    return { session, link };
  });

const summary = (link: TenantLink) => ({
  link_id: link.id,
  tenant_name: link.tenantName,
  server_origin: link.serverOrigin,
  status: link.status,
  billing_status: billingHeader(link),
  created_at: link.createdAt,
});

export const getAccount = Effect.fn("links.getAccount")(function* () {
  const session = yield* requireAccount;
  const account = yield* (yield* LinkStore).billingAccount(session.id);
  return { id: session.id, email: session.email, has_billing: Boolean(account?.stripeCustomerId) };
});

export const listTenants = Effect.fn("links.listTenants")(function* () {
  const session = yield* requireAccount;
  const links = yield* (yield* LinkStore).listForAccount(session.id, yield* nowSeconds);
  return { tenants: links.map(summary) };
});

export const getAccountTenant = Effect.fn("links.getAccountTenant")(function* (id: string) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const now = yield* nowSeconds;
  let { link } = yield* ownedLink(id);
  // Fresh from Stripe, which also refreshes the cached status. The page still works if Stripe does not.
  const subscription = link.stripeSubscriptionId
    ? yield* stripe.getSubscription(link.stripeSubscriptionId).pipe(
        Effect.tap((found) => (found ? syncSubscription(found) : Effect.void)),
        Effect.catchTag("StripeError", (error) => Effect.logError("Stripe: reading a subscription failed", error.message).pipe(Effect.as(null))),
      )
    : null;
  link = (yield* links.get(id)) ?? link;
  return {
    ...summary(link),
    local_tenant_id: link.localTenantId,
    server_version: link.serverVersion,
    fingerprint: yield* Effect.promise(() => keyFingerprint(link.publicKey)),
    subscription: subscription
      ? {
          status: subscription.status,
          free_until: subscription.status === "trialing" ? subscription.trial_end : null,
          current_period_end: subscription.current_period_end,
          cancel_at_period_end: subscription.cancel_at_period_end,
        }
      : null,
    can_resubscribe: link.status === "active" && !isLive(link.stripeStatus),
    rekey_code_expires_at: link.rekeyCodeHash && (link.rekeyCodeExpiresAt ?? 0) > now ? link.rekeyCodeExpiresAt : null,
  };
});

export const createPortalSession = Effect.fn("links.portal")(function* () {
  const session = yield* requireAccount;
  const stripe = yield* Stripe;
  const account = yield* (yield* LinkStore).billingAccount(session.id);
  if (!account?.stripeCustomerId) return yield* invalidRequest("This account has no billing yet.");
  const portal = yield* stripe
    .createPortalSession({ customer: account.stripeCustomerId, returnUrl: `${yield* publicUrl}/services/account` })
    .pipe(
      Effect.catchTag("StripeError", (error) =>
        Effect.logError("Stripe: creating a portal session failed", error.message).pipe(Effect.andThen(Effect.fail(servicesUnavailable()))),
      ),
    );
  return { url: portal.url };
});

/** `POST /account/tenants/:id/checkout`: a new subscription, with no free period, for a tenant without a live one. */
export const createTenantCheckout = Effect.fn("links.checkout")(function* (id: string) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const owned = yield* ownedLink(id);
  const session = owned.session;
  let link = owned.link;
  if (link.status === "revoked") return yield* linkRevoked();
  if (link.status !== "active") return yield* linkNotActive();
  if (link.stripeSubscriptionId) {
    // The cache may be stale; never start a second live subscription.
    const current = yield* stripe.getSubscription(link.stripeSubscriptionId).pipe(
      Effect.catchTag("StripeError", () => Effect.fail(servicesUnavailable("Stripe is unavailable. Try again later."))),
    );
    if (current) yield* syncSubscription(current).pipe(Effect.catchTag("StripeError", () => Effect.void));
    link = (yield* links.get(id)) ?? link;
  }
  if (isLive(link.stripeStatus)) {
    return yield* invalidRequest("This tenant already has a subscription. Manage it in the billing portal.");
  }
  const account = yield* links.billingAccount(session.id);
  if (!account) return yield* forbidden("This account has no billing profile.");
  return { checkout_url: yield* checkoutUrl(link, account, { trial: false }) };
});

/** `POST /account/tenants/:id/rekey-code`: a one-time code for moving the link to another server. */
export const createRekeyCode = Effect.fn("links.rekeyCode")(function* (id: string) {
  const links = yield* LinkStore;
  const { session, link } = yield* ownedLink(id);
  if (link.status === "revoked") return yield* linkRevoked();
  if (link.status !== "active") return yield* linkNotActive();
  const code = newRekeyCode();
  const expiresAt = (yield* nowSeconds) + REKEY_CODE_TTL_SECONDS;
  if (!(yield* links.setRekeyCode(id, session.id, yield* codeHash(id, code), expiresAt))) return yield* linkNotActive();
  yield* audit("rekey_code_created", link, `account:${session.id}`, {}, session.id);
  return { code, expires_at: expiresAt };
});

/** `POST /account/tenants/:id/revoke`. Revoking twice is harmless. */
export const revokeTenant = Effect.fn("links.revoke")(function* (id: string) {
  const { session, link } = yield* ownedLink(id);
  if (link.status === "pending") return yield* linkNotActive();
  if (link.status === "active") yield* revokeLink(link, `account:${session.id}`);
});