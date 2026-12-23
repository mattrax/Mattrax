import { Effect } from "effect";
import {
  bytesEqual,
  codeHash,
  conflict,
  DAY,
  decodeBase64,
  forbidden,
  invalidRequest,
  newCode,
  nowSeconds,
  normaliseOrigin,
  normaliseTenantName,
  paymentRequired,
  randomId,
  servicesUnavailable,
  sha256HexOfBytes,
  tooManyRequests,
  validTenantId,
} from "./common";
import { Forbidden, NotFound, Unauthorized } from "./api";
import { BILLABLE_HEARTBEAT_WINDOW, billingUrlFor, hasLiveSubscriptionNow, linkBilling, onSubscriptionComplete, setLinkStatus } from "./billing";
import { authenticateLink, authenticateNewKey } from "./signed";
import { LinkStore } from "./link-store";
import type { LinkApproval, TenantLink } from "./link-store";
import { ServicesConfig } from "./platform";
import { signPushCsr } from "./vendor";
import { checkPlatformAttestation } from "./attestation";
import { Database } from "./store";

export const APPROVAL_TTL_SECONDS = 30 * 60;
export const APNS_SIGNS_PER_DAY = 50;
export const CALLBACK_PATH = "/services/link/callback";

export interface CurrentUser {
  readonly id: string;
  readonly name: string;
  readonly email: string;
}

export const linkView = (link: TenantLink, billingStatus: string | null) => ({
  id: link.id,
  organization_id: link.organizationId,
  tenant_id: link.tenantId,
  tenant_name: link.tenantName,
  server_origin: link.serverOrigin,
  hosted: link.hosted,
  status: link.status,
  approved_by: link.approvedBy,
  approved_at: link.approvedAt,
  last_heartbeat_at: link.lastHeartbeatAt,
  server_version: link.serverVersion,
  active_devices: link.activeDevices,
  apns_expires_at: link.apnsExpiresAt,
  warnings: [...link.warnings],
  billing_status: billingStatus as "free" | "active" | "none" | "lapsed" | null,
});

const requireRole = (organizationId: string, user: CurrentUser, roles: readonly string[]) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const role = yield* links.membership(organizationId, user.id);
    if (!role || !roles.some((allowed) => role.split(",").includes(allowed))) {
      return yield* Effect.fail(new NotFound({ code: "not_found", message: "Not found." }));
    }
    return role;
  });

export const platformKeyFor = (origin: string) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    return config.platformKeys[origin] ?? null;
  });

const paysNow = (organizationId: string) =>
  hasLiveSubscriptionNow(organizationId).pipe(Effect.mapError(() => servicesUnavailable()));

const callbackRedirect = (approval: LinkApproval, code: string, state: string) =>
  `${approval.serverOrigin}${CALLBACK_PATH}?code=${encodeURIComponent(code)}&state=${encodeURIComponent(state)}`;

export interface StartCheckout {
  readonly approvalId: string;
  readonly organizationId: string;
  readonly user: CurrentUser;
}

export const createApproval = <R>(
  user: CurrentUser,
  input: {
    readonly organization_id: string;
    readonly origin: string;
    readonly tenant_id: string;
    readonly name: string;
    readonly key_sha256: string;
    readonly requested_by: string;
    readonly state: string;
  },
  checkout: (input: StartCheckout) => Effect.Effect<string, never, R>,
) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    yield* requireRole(input.organization_id, user, ["owner", "admin"]);
    const origin = normaliseOrigin(input.origin);
    if (!origin) return yield* Effect.fail(invalidRequest("The server origin must be https, or http on localhost."));
    if (!validTenantId(input.tenant_id)) return yield* Effect.fail(invalidRequest("The tenant ID is not valid."));
    const name = normaliseTenantName(input.name);
    if (!name) return yield* Effect.fail(invalidRequest("The tenant name must be 1 to 64 printable characters."));
    if (!/^[0-9a-f]{64}$/.test(input.key_sha256)) return yield* Effect.fail(invalidRequest("The key hash is not valid."));
    if (input.requested_by.length > 256) return yield* Effect.fail(invalidRequest("requested_by is too long."));
    if (input.state.length === 0 || input.state.length > 4096) return yield* Effect.fail(invalidRequest("The state is not valid."));

    const platform = yield* platformKeyFor(origin);
    const hosted = platform !== null;
    const id = yield* randomId("la");
    yield* links.insertApproval({
      id,
      userId: user.id,
      organizationId: input.organization_id,
      serverOrigin: origin,
      tenantId: input.tenant_id,
      tenantName: name,
      requestedBy: input.requested_by,
      keySha256: input.key_sha256,
      hosted,
      state: input.state,
      expiresAt: now + APPROVAL_TTL_SECONDS,
      createdAt: now,
    });
    if (!hosted && !(yield* paysNow(input.organization_id))) {
      const checkoutUrl = yield* checkout({ approvalId: id, organizationId: input.organization_id, user });
      return { checkout_url: checkoutUrl };
    }
    return yield* issueCode(id, user);
  });

const issueCode = (approvalId: string, user: CurrentUser) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    const approval = yield* links.approvalById(approvalId);
    if (!approval || approval.userId !== user.id) return yield* Effect.fail(new NotFound({ code: "not_found", message: "Not found." }));
    if (approval.linkId) return yield* Effect.fail(conflict("approval_completed", "This approval already created a server link."));
    if (approval.expiresAt <= now) return yield* Effect.fail(conflict("approval_expired", "This approval has expired. Start again from the server."));
    if (!approval.hosted && !(yield* paysNow(approval.organizationId))) {
      return yield* Effect.fail(paymentRequired(yield* billingUrlFor(approval.organizationId)));
    }
    const code = yield* newCode;
    yield* links.setApprovalCode(approval.id, yield* codeHash(code));
    return { redirect: callbackRedirect(approval, code, approval.state) };
  });

export const finishApproval = (user: CurrentUser, approvalId: string) => issueCode(approvalId, user);

export const completeLink = (input: {
  readonly code: string;
  readonly public_key: string;
  readonly origin: string;
  readonly tenant_id: string;
  readonly attestation?: { readonly key_id: string; readonly signature: string } | undefined;
}) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    const publicKey = decodeBase64(input.public_key);
    if (!publicKey || publicKey.length !== 1952) return yield* Effect.fail(invalidRequest("The public key is not a raw ML-DSA-65 key."));
    yield* authenticateNewKey(publicKey);

    const approval = yield* links.approvalByCodeHash(yield* codeHash(input.code));
    if (!approval) return yield* Effect.fail(forbidden("That code is wrong, expired or already used."));
    const keyHash = yield* sha256HexOfBytes(publicKey);
    if (keyHash !== approval.keySha256 || input.origin !== approval.serverOrigin || input.tenant_id !== approval.tenantId) {
      return yield* Effect.fail(forbidden("The link request does not match the approval."));
    }

    if (approval.linkId) {
      const existing = yield* links.linkById(approval.linkId);
      if (!existing || !bytesEqual(existing.publicKey, publicKey)) {
        return yield* Effect.fail(conflict("approval_completed", "This approval already created a different server link."));
      }
      return yield* completedResponse(existing);
    }
    if (approval.expiresAt <= now) return yield* Effect.fail(forbidden("That code is wrong, expired or already used."));

    if (approval.hosted) {
      const platform = yield* platformKeyFor(approval.serverOrigin);
      if (!platform) return yield* Effect.fail(forbidden("This origin is not a platform origin."));
      const valid = yield* checkPlatformAttestation(platform, input.attestation, {
        code: input.code,
        origin: input.origin,
        tenantId: input.tenant_id,
        publicKey: input.public_key,
      });
      if (!valid) return yield* Effect.fail(new Unauthorized({ code: "attestation_invalid", message: "The platform attestation is missing or invalid." }));
    }

    const existingKey = yield* links.linkByKey(publicKey);
    if (existingKey) return yield* existingLinkFor(approval.id, existingKey);

    const id = yield* randomId("tl");
    const inserted = yield* links.insertLinkForApproval(
      {
        id,
        organizationId: approval.organizationId,
        serverOrigin: approval.serverOrigin,
        tenantId: approval.tenantId,
        tenantName: approval.tenantName,
        publicKey,
        hosted: approval.hosted,
        status: "active",
        approvedBy: approval.userId,
        approvedAt: now,
        createdAt: now,
      },
      approval.id,
    );
    if (!inserted) {
      const winner = yield* links.linkByKey(publicKey);
      if (!winner) return yield* Effect.fail(servicesUnavailable());
      return yield* existingLinkFor(approval.id, winner);
    }
    const link = yield* links.linkById(id);
    if (!link) return yield* Effect.fail(servicesUnavailable());
    yield* links.audit({ id: yield* randomId("ae"), at: now, actor: `user:${approval.userId}`, event: "link_activated", userId: approval.userId, organizationId: approval.organizationId, tenantLinkId: id });
    yield* onSubscriptionComplete(link.organizationId);
    return yield* completedResponse(link);
  });

/** A link already holds the key: a concurrent completion of the same approval returns it, anything else conflicts. */
const existingLinkFor = (approvalId: string, existing: TenantLink) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const current = yield* links.approvalById(approvalId);
    if (current?.linkId !== existing.id) return yield* Effect.fail(conflict("link_key_in_use", "This server key is already linked."));
    return yield* completedResponse(existing);
  });

const completedResponse = (link: TenantLink) =>
  approverOf(link.approvedBy).pipe(
    Effect.map((approver) => ({ link_id: link.id, organization_id: link.organizationId, hosted: link.hosted, approver })),
  );

const approverOf = (userId: string) =>
  Effect.gen(function* () {
    const db = yield* Database;
    const row = yield* Effect.tryPromise(() =>
      db.prepare("SELECT id, name, email FROM user WHERE id = ?1").bind(userId).first<{ id: string; name: string; email: string }>(),
    ).pipe(Effect.orDie);
    return { user_id: row?.id ?? userId, name: row?.name ?? "", email: row?.email ?? "" };
  });

const activeOrFail = (link: TenantLink) =>
  link.status === "revoked" ? Effect.fail(new Forbidden({ code: "link_revoked", message: "This server's link was revoked." })) : Effect.void;

export const heartbeat = (input: {
  readonly origin: string;
  readonly version: string;
  readonly active_devices: number;
  readonly apns_expires_at: number | null;
  readonly warnings: readonly string[];
}) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    const { link } = yield* authenticateLink;
    yield* activeOrFail(link);
    const origin = normaliseOrigin(input.origin);
    if (!origin) return yield* Effect.fail(invalidRequest("The reported origin is not a server origin."));
    if (link.hosted && origin !== link.serverOrigin) {
      return yield* Effect.fail(invalidRequest("A Mattrax Cloud link can't change its origin."));
    }
    if (!link.hosted && (yield* platformKeyFor(origin))) {
      return yield* Effect.fail(invalidRequest("A self-hosted link can't report a platform origin."));
    }
    if (!Number.isInteger(input.active_devices) || input.active_devices < 0 || input.active_devices > 10_000_000) {
      return yield* Effect.fail(invalidRequest("active_devices is not a valid count."));
    }
    if (input.warnings.length > 20 || input.warnings.some((warning) => warning.length > 200)) {
      return yield* Effect.fail(invalidRequest("Too many warnings, or one is too long."));
    }
    yield* links.recordHeartbeat(link.id, {
      serverOrigin: origin,
      serverVersion: input.version,
      activeDevices: input.active_devices,
      apnsExpiresAt: input.apns_expires_at,
      warnings: input.warnings,
      at: now,
    });
    const updated = yield* links.linkById(link.id);
    return yield* linkBilling(updated ?? link);
  });

export const signApnsCsr = (input: { readonly csr: string }) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    const { link } = yield* authenticateLink;
    yield* activeOrFail(link);
    const csrDer = decodeBase64(input.csr);
    if (!csrDer) return yield* Effect.fail(invalidRequest("The CSR is not valid base64."));
    if (!link.hosted) {
      const billing = yield* linkBilling(link);
      if (billing.billing_status === "lapsed") return yield* Effect.fail(paymentRequired(billing.billing_url ?? null));
    }
    const signedToday = yield* links.countAudit(link.id, "apns_signed", now - DAY);
    if (signedToday >= APNS_SIGNS_PER_DAY) {
      return yield* Effect.fail(tooManyRequests("This server has reached today's APNs signing limit. Try again tomorrow."));
    }
    const plist = yield* signPushCsr(csrDer);
    yield* links.audit({ id: yield* randomId("ae"), at: now, actor: `server:${link.id}`, event: "apns_signed", tenantLinkId: link.id, organizationId: link.organizationId });
    return { plist: new TextDecoder().decode(plist) };
  });

export const unlinkMe = () =>
  Effect.gen(function* () {
    const { link } = yield* authenticateLink;
    yield* setLinkStatus(link, "revoked");
  });

export const revokeLink = (user: CurrentUser, linkId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const link = yield* links.linkById(linkId);
    if (!link) return yield* Effect.fail(new NotFound({ code: "not_found", message: "Not found." }));
    yield* requireRole(link.organizationId, user, ["owner", "admin"]);
    if (link.hosted) return yield* Effect.fail(new Forbidden({ code: "hosted_link", message: "Mattrax Cloud links end when the server's tenant is purged." }));
    yield* setLinkStatus(link, "revoked");
    const updated = (yield* links.linkById(linkId)) ?? link;
    const billing = yield* linkBilling(updated);
    return linkView(updated, billing.billing_status);
  });

export const organizationsFor = (user: CurrentUser) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    return yield* links.organizationsFor(user.id);
  });

export const listLinks = (user: CurrentUser, organizationId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    yield* requireRole(organizationId, user, ["owner", "admin", "member"]);
    const rows = yield* links.linksForOrganization(organizationId);
    const billable = yield* links.billableDevicesForOrganization(organizationId, now - BILLABLE_HEARTBEAT_WINDOW);
    const views = [];
    for (const link of rows) {
      const billing = yield* linkBilling(link);
      views.push(linkView(link, billing.billing_status));
    }
    return { links: views, billable_devices: billable };
  });

export const getLink = (user: CurrentUser, linkId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const link = yield* links.linkById(linkId);
    if (!link) return yield* Effect.fail(new NotFound({ code: "not_found", message: "Not found." }));
    yield* requireRole(link.organizationId, user, ["owner", "admin", "member"]);
    const billing = yield* linkBilling(link);
    const approver = yield* approverOf(link.approvedBy);
    return { ...linkView(link, billing.billing_status), approver: { id: approver.user_id, name: approver.name, email: approver.email } };
  });

