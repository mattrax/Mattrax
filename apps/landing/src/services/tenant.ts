/**
 * The signed tenant API (`/tenants/me*`): link state, APNs CSR signing,
 * email and unlinking.
 *
 * APNs signing and email are writes that the server's outbox retries, so
 * each reserves an audit event keyed by the request ID before doing the
 * work. The reservation also enforces the tenant's caps in the same
 * statement, so concurrent requests cannot overshoot them.
 */
import { Effect } from "effect";
import { isDailyLimit, secondsUntilUtcMidnight, setRetryAfter } from "./accounts";
import { base64ToBytes, bytesToBase64 } from "./apple";
import { requireBilling, revokeLink } from "./billing";
import { conflict, invalidRequest, newId, normaliseEmail, nowSeconds, rateLimited, servicesUnavailable } from "./common";
import type { TenantLink } from './link-store';
import { Mailer } from "./platform";
import { authenticateLink } from './signed';
import type { SignedRequest } from './signed';
import { sha256Hex, signPushCsr } from "./vendor";
import { AuditStore } from './store';
import type { CapFilter, RequestEvent, Reservation } from './store';
import { BadRequest } from "./api";
import { isTemplateId, renderTemplate } from "./templates";

/** A reservation younger than this belongs to a Worker that may still be working on it. */
export const RESERVATION_STALE_SECONDS = 2 * 60;

/** Caps over a rolling day of audit events. ?3 is the link, ?5 the event and ?8 the recipient. */
export const TENANT_CAPS = {
  apnsSignatures: 10,
  emails: 500,
  emailsTrialing: 50,
  emailsPerRecipient: 20,
  emailsPerRecipientAllTenants: 50,
  loginCodes: 200,
  loginCodesPerRecipient: 10,
} as const;

const perTenant = (limit: number): CapFilter => ({ where: "tenant_link_id = ?3 AND event = ?5", limit });
const perTenantRecipient = (limit: number): CapFilter => ({ where: "tenant_link_id = ?3 AND event = ?5 AND recipient = ?8", limit });

/** `login_code` has its own buckets and skips the cross-tenant cap, so it cannot crowd out other mail or another tenant's sign-ins. */
function emailCaps(loginCode: boolean, link: TenantLink): readonly [CapFilter, ...CapFilter[]] {
  if (loginCode) return [perTenant(TENANT_CAPS.loginCodes), perTenantRecipient(TENANT_CAPS.loginCodesPerRecipient)];
  return [
    perTenant(link.stripeStatus === "trialing" ? TENANT_CAPS.emailsTrialing : TENANT_CAPS.emails),
    perTenantRecipient(TENANT_CAPS.emailsPerRecipient),
    {
      where: "event = ?5 AND tenant_link_id IS NOT NULL AND recipient = ?8",
      limit: TENANT_CAPS.emailsPerRecipientAllTenants,
    },
  ];
}

interface IdempotentWork<A, E, R> {
  readonly link: TenantLink;
  readonly signed: SignedRequest;
  readonly event: string;
  readonly recipient: string | null;
  readonly metadata: Record<string, string | number | boolean | null>;
  readonly caps: readonly [CapFilter, ...CapFilter[]];
  /** Does the work; returns the result and the outcome to store. */
  readonly run: (eventId: string) => Effect.Effect<{ readonly result: A; readonly outcome: string }, E, R>;
  /** Answers a retry of finished work from its stored outcome, without counting against caps. */
  readonly replay: (outcome: string) => Effect.Effect<A, E, R>;
}

/**
 * Run a tenant write at most once per request ID. Looks up the request
 * first; with no row, reserves one within the caps; runs the work; and marks
 * it done, or deletes the reservation if the work failed so a retry can try again.
 */
const idempotent = <A, E, R>(work: IdempotentWork<A, E, R>) =>
  Effect.gen(function* () {
    const audit = yield* AuditStore;
    const now = yield* nowSeconds;
    const reservation: Reservation = {
      id: newId("ae"),
      linkId: work.link.id,
      requestId: work.signed.requestId,
      bodySha256: work.signed.bodySha256,
      actor: `server:${work.link.id}`,
      event: work.event,
      recipient: work.recipient,
      metadata: work.metadata,
    };

    const runReserved = (eventId: string) =>
      work.run(eventId).pipe(
        Effect.onError(() => audit.release(eventId)),
        Effect.tap(({ outcome }) => audit.complete(eventId, outcome)),
        Effect.map(({ result }) => result),
      );

    const answer = (existing: RequestEvent) =>
      Effect.gen(function* () {
        if (existing.body_sha256 !== work.signed.bodySha256) {
          return yield* conflict("request_id_reused", "This request ID was already used for a different request.");
        }
        if (existing.state === "done") return yield* work.replay(existing.outcome ?? "");
        const reservedAt = existing.reserved_at ?? now;
        if (reservedAt > now - RESERVATION_STALE_SECONDS) {
          yield* setRetryAfter(reservedAt + RESERVATION_STALE_SECONDS - now);
          return yield* conflict("request_in_progress", "This request is still being processed. Retry shortly.");
        }
        // Left by a Worker that died; take it over unless another retry already has.
        if (!(yield* audit.takeOver(existing.id, reservedAt, now))) {
          yield* setRetryAfter(RESERVATION_STALE_SECONDS);
          return yield* conflict("request_in_progress", "This request is still being processed. Retry shortly.");
        }
        return yield* runReserved(existing.id);
      });

    const existing = yield* audit.findRequest(work.link.id, work.signed.requestId);
    if (existing) return yield* answer(existing);
    if (yield* audit.reserve(reservation, work.caps, now)) return yield* runReserved(reservation.id);
    // Nothing reserved: either a concurrent request took the ID, or a cap is full.
    const raced = yield* audit.findRequest(work.link.id, work.signed.requestId);
    if (raced) return yield* answer(raced);
    return yield* rateLimited(yield* audit.capRetryAfter(reservation, work.caps, now), "Too many requests for this tenant. Try again later.");
  });

/** `GET /tenants/me`. Never refused for billing; the header carries the status. */
export const getTenant = Effect.fn("tenant.get")(function* () {
  const { link } = yield* authenticateLink;
  return {
    link_id: link.id,
    kind: link.kind,
    status: link.status,
    tenant_name: link.tenantName,
    server_origin: link.serverOrigin,
    local_tenant_id: link.localTenantId,
  };
});

/** `POST /tenants/me/apns/sign`. Signing is deterministic, so a replay re-signs and gets the same plist. */
export const signApnsCsr = Effect.fn("tenant.signApnsCsr")(function* (input: { readonly csr_der: string }) {
  const authenticated = yield* authenticateLink;
  const link = yield* requireBilling(authenticated.link);
  let csr: Uint8Array<ArrayBuffer>;
  try {
    csr = base64ToBytes(input.csr_der.replaceAll(/\s+/g, ""));
  } catch {
    return yield* invalidRequest("csr_der must be base64 of a DER CSR.");
  }
  if (csr.length === 0) return yield* invalidRequest("csr_der must be base64 of a DER CSR.");
  const sign = signPushCsr(csr).pipe(Effect.map((plist) => bytesToBase64(plist)));
  return yield* idempotent({
    link,
    signed: authenticated.signed,
    event: "apns_signed",
    recipient: null,
    metadata: {},
    caps: [perTenant(TENANT_CAPS.apnsSignatures)],
    run: () =>
      sign.pipe(
        Effect.flatMap((plist) => Effect.promise(() => sha256Hex(plist)).pipe(Effect.map((digest) => ({ result: { plist }, outcome: digest })))),
      ),
    replay: () => sign.pipe(Effect.map((plist) => ({ plist }))),
  });
});

export interface SendEmailInput {
  readonly template_id: string;
  readonly to: string;
  readonly params: unknown;
}

const invalidTemplateParams = (message: string) => new BadRequest({ code: "invalid_template_params", message });

/** `POST /tenants/me/email`: one templated email to one recipient, sent through Mattrax. */
export const sendEmail = Effect.fn("tenant.sendEmail")(function* (input: SendEmailInput) {
  const authenticated = yield* authenticateLink;
  const mailer = yield* Mailer;
  const templateId = input.template_id;
  if (!isTemplateId(templateId)) return yield* invalidTemplateParams(`Unknown template ${JSON.stringify(templateId)}.`);
  const loginCode = templateId === "login_code";
  // Login codes are never refused for billing, so admins can always sign in to fix it.
  const link = loginCode ? authenticated.link : yield* requireBilling(authenticated.link);
  const to = normaliseEmail(input.to);
  if (!to) return yield* invalidRequest("to must be one email address.");
  const mail = renderTemplate(templateId, input.params, {
    tenantName: link.tenantName,
    serverOrigin: link.serverOrigin,
    hosted: link.kind === "hosted",
  });
  if (!mail) return yield* invalidTemplateParams(`The params do not match the ${templateId} template.`);

  return yield* idempotent({
    link,
    signed: authenticated.signed,
    event: loginCode ? "login_code_sent" : "email_sent",
    recipient: to,
    metadata: { template: templateId },
    caps: emailCaps(loginCode, link),
    run: (eventId) =>
      mailer.send({ to, ...mail }).pipe(
        Effect.map((messageId) => ({ result: { message_id: messageId ?? eventId }, outcome: messageId ?? eventId })),
        Effect.catchTag("MailError", (error) =>
          Effect.gen(function* () {
            yield* Effect.logError("Sending a tenant email failed", error.cause);
            // The quota is shared by every tenant; queued mail waits for it to reset.
            if (isDailyLimit(error.cause)) yield* setRetryAfter(secondsUntilUtcMidnight(yield* nowSeconds));
            return yield* servicesUnavailable("We could not send the email. Try again later.");
          }),
        ),
      ),
    replay: (outcome) => Effect.succeed({ message_id: outcome }),
  });
});

/** `DELETE /tenants/me`: unlink. */
export const unlinkTenant = Effect.fn("tenant.unlink")(function* () {
  const { link } = yield* authenticateLink;
  yield* revokeLink(link, `server:${link.id}`);
});