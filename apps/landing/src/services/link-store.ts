import { Context, Effect, Layer } from "effect";
import { FREE_DEVICES_PER_SERVER } from "./constants";
import { Database, blob } from "./store";

export type LinkStatus = "active" | "revoked";

export interface TenantLink {
  readonly id: string;
  readonly organizationId: string;
  readonly serverOrigin: string;
  readonly tenantId: string;
  readonly tenantName: string;
  readonly publicKey: Uint8Array<ArrayBuffer>;
  readonly hosted: boolean;
  readonly status: LinkStatus;
  readonly approvedBy: string;
  readonly approvedAt: number;
  readonly lastHeartbeatAt: number | null;
  readonly serverVersion: string | null;
  readonly activeDevices: number;
  readonly apnsExpiresAt: number | null;
  readonly warnings: readonly string[];
  readonly apnsNoticeSent: readonly string[];
  readonly createdAt: number;
}

export interface LinkApproval {
  readonly id: string;
  readonly userId: string;
  readonly organizationId: string;
  readonly serverOrigin: string;
  readonly tenantId: string;
  readonly tenantName: string;
  readonly requestedBy: string;
  readonly keySha256: string;
  readonly hosted: boolean;
  readonly state: string;
  readonly codeHash: string | null;
  readonly linkId: string | null;
  readonly expiresAt: number;
  readonly createdAt: number;
}

export type NewLink = Omit<TenantLink, "lastHeartbeatAt" | "serverVersion" | "activeDevices" | "apnsExpiresAt" | "warnings" | "apnsNoticeSent">;

export type NewApproval = Omit<LinkApproval, "codeHash" | "linkId">;

export interface Heartbeat {
  readonly serverOrigin: string;
  readonly serverVersion: string;
  readonly activeDevices: number;
  readonly apnsExpiresAt: number | null;
  readonly warnings: readonly string[];
  readonly at: number;
}

export interface MemberRow {
  readonly organizationId: string;
  readonly userId: string;
  readonly role: string;
  readonly email: string;
}

interface LinkRow {
  id: string;
  organization_id: string;
  server_origin: string;
  tenant_id: string;
  tenant_name: string;
  public_key: unknown;
  hosted: number;
  status: LinkStatus;
  approved_by: string;
  approved_at: number;
  last_heartbeat_at: number | null;
  server_version: string | null;
  active_devices: number;
  apns_expires_at: number | null;
  warnings: string;
  apns_notice_sent: string;
  created_at: number;
}

interface ApprovalRow {
  id: string;
  user_id: string;
  organization_id: string;
  server_origin: string;
  tenant_id: string;
  tenant_name: string;
  requested_by: string;
  key_sha256: string;
  hosted: number;
  state: string;
  code_hash: string | null;
  link_id: string | null;
  expires_at: number;
  created_at: number;
}

const fromLink = (row: LinkRow): TenantLink => ({
  id: row.id,
  organizationId: row.organization_id,
  serverOrigin: row.server_origin,
  tenantId: row.tenant_id,
  tenantName: row.tenant_name,
  publicKey: blob(row.public_key),
  hosted: row.hosted === 1,
  status: row.status,
  approvedBy: row.approved_by,
  approvedAt: row.approved_at,
  lastHeartbeatAt: row.last_heartbeat_at,
  serverVersion: row.server_version,
  activeDevices: row.active_devices,
  apnsExpiresAt: row.apns_expires_at,
  warnings: JSON.parse(row.warnings) as string[],
  apnsNoticeSent: JSON.parse(row.apns_notice_sent) as string[],
  createdAt: row.created_at,
});

const fromApproval = (row: ApprovalRow): LinkApproval => ({
  id: row.id,
  userId: row.user_id,
  organizationId: row.organization_id,
  serverOrigin: row.server_origin,
  tenantId: row.tenant_id,
  tenantName: row.tenant_name,
  requestedBy: row.requested_by,
  keySha256: row.key_sha256,
  hosted: row.hosted === 1,
  state: row.state,
  codeHash: row.code_hash,
  linkId: row.link_id,
  expiresAt: row.expires_at,
  createdAt: row.created_at,
});

const make = Effect.gen(function* () {
  const db = yield* Database;
  const first = <T>(sql: string, ...binds: unknown[]) =>
    Effect.orDie(Effect.tryPromise(() => db.prepare(sql).bind(...binds).first<T>()));
  const all = <T>(sql: string, ...binds: unknown[]) =>
    Effect.orDie(Effect.tryPromise(() => db.prepare(sql).bind(...binds).all<T>())).pipe(Effect.map((result) => result.results));
  const run = (sql: string, ...binds: unknown[]) =>
    Effect.orDie(Effect.tryPromise(() => db.prepare(sql).bind(...binds).run())).pipe(
      Effect.map((result) => result.meta.changes ?? 0),
    );

  const linkById = (id: string) =>
    first<LinkRow>("SELECT * FROM tenant_links WHERE id = ?1", id).pipe(Effect.map((row) => (row ? fromLink(row) : null)));

  const linkByKey = (publicKey: Uint8Array<ArrayBuffer>) =>
    first<LinkRow>("SELECT * FROM tenant_links WHERE public_key = ?1", publicKey).pipe(
      Effect.map((row) => (row ? fromLink(row) : null)),
    );

  const linksForOrganization = (organizationId: string) =>
    all<LinkRow>("SELECT * FROM tenant_links WHERE organization_id = ?1 ORDER BY created_at DESC", organizationId).pipe(
      Effect.map((rows) => rows.map(fromLink)),
    );

  /**
   * Inserts the link and records it on its approval in one transaction, so a
   * concurrent completion sees both or neither. Returns false when another
   * link already holds the key; the caller reads that link to decide.
   */
  const insertLinkForApproval = (link: NewLink, approvalId: string) =>
    Effect.tryPromise(() =>
      db.batch([
        db
          .prepare(
            "INSERT INTO tenant_links (id, organization_id, server_origin, tenant_id, tenant_name, public_key, hosted, status, approved_by, approved_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
          )
          .bind(
            link.id,
            link.organizationId,
            link.serverOrigin,
            link.tenantId,
            link.tenantName,
            link.publicKey,
            link.hosted ? 1 : 0,
            link.status,
            link.approvedBy,
            link.approvedAt,
            link.createdAt,
          ),
        db.prepare("UPDATE link_approvals SET link_id = ?2 WHERE id = ?1 AND link_id IS NULL").bind(approvalId, link.id),
      ]),
    ).pipe(
      Effect.as(true),
      Effect.catch((error) =>
        linkByKey(link.publicKey).pipe(Effect.flatMap((existing) => (existing ? Effect.succeed(false) : Effect.die(error)))),
      ),
    );

  const setStatus = (id: string, status: LinkStatus) =>
    run("UPDATE tenant_links SET status = ?2 WHERE id = ?1 AND status != ?2", id, status);

  const recordHeartbeat = (id: string, heartbeat: Heartbeat) =>
    run(
      "UPDATE tenant_links SET server_origin = ?2, server_version = ?3, active_devices = ?4, apns_expires_at = ?5, warnings = ?6, last_heartbeat_at = ?7 WHERE id = ?1",
      id,
      heartbeat.serverOrigin,
      heartbeat.serverVersion,
      heartbeat.activeDevices,
      heartbeat.apnsExpiresAt,
      JSON.stringify(heartbeat.warnings),
      heartbeat.at,
    );

  const setApnsNoticeSent = (id: string, sent: readonly string[]) =>
    run("UPDATE tenant_links SET apns_notice_sent = ?2 WHERE id = ?1", id, JSON.stringify(sent));

  const billableDevicesForOrganization = (organizationId: string, since: number) =>
    first<{ total: number | null }>(
      "SELECT SUM(MAX(active_devices - ?3, 0)) AS total FROM tenant_links WHERE organization_id = ?1 AND hosted = 1 AND status = 'active' AND last_heartbeat_at >= ?2",
      organizationId,
      since,
      FREE_DEVICES_PER_SERVER,
    ).pipe(Effect.map((row) => row?.total ?? 0));

  const approvalById = (id: string) =>
    first<ApprovalRow>("SELECT * FROM link_approvals WHERE id = ?1", id).pipe(
      Effect.map((row) => (row ? fromApproval(row) : null)),
    );

  const approvalByCodeHash = (codeHash: string) =>
    first<ApprovalRow>("SELECT * FROM link_approvals WHERE code_hash = ?1", codeHash).pipe(
      Effect.map((row) => (row ? fromApproval(row) : null)),
    );

  const insertApproval = (approval: NewApproval) =>
    run(
      "INSERT INTO link_approvals (id, user_id, organization_id, server_origin, tenant_id, tenant_name, requested_by, key_sha256, hosted, state, expires_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
      approval.id,
      approval.userId,
      approval.organizationId,
      approval.serverOrigin,
      approval.tenantId,
      approval.tenantName,
      approval.requestedBy,
      approval.keySha256,
      approval.hosted ? 1 : 0,
      approval.state,
      approval.expiresAt,
      approval.createdAt,
    );

  const setApprovalCode = (id: string, codeHash: string) =>
    run("UPDATE link_approvals SET code_hash = ?2 WHERE id = ?1 AND link_id IS NULL", id, codeHash);

  const membership = (organizationId: string, userId: string) =>
    first<{ role: string }>("SELECT role FROM member WHERE organizationId = ?1 AND userId = ?2", organizationId, userId).pipe(
      Effect.map((row) => row?.role ?? null),
    );

  const membersWithRoles = (organizationId: string, roles: readonly string[]) =>
    all<{ organization_id: string; user_id: string; role: string; email: string }>(
      `SELECT m.organizationId AS organization_id, m.userId AS user_id, m.role, u.email FROM member m JOIN user u ON u.id = m.userId WHERE m.organizationId = ?1 AND m.role IN (${roles.map((_, index) => `?${index + 2}`).join(", ")})`,
      organizationId,
      ...roles,
    ).pipe(
      Effect.map((rows): MemberRow[] =>
        rows.map((row) => ({ organizationId: row.organization_id, userId: row.user_id, role: row.role, email: row.email })),
      ),
    );

  const audit = (event: { id: string; at: number; actor: string; event: string; userId?: string | null; organizationId?: string | null; tenantLinkId?: string | null; metadata?: unknown }) =>
    run(
      "INSERT INTO audit_events (id, occurred_at, actor, event, user_id, organization_id, tenant_link_id, metadata) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
      event.id,
      event.at,
      event.actor,
      event.event,
      event.userId ?? null,
      event.organizationId ?? null,
      event.tenantLinkId ?? null,
      JSON.stringify(event.metadata ?? {}),
    );

  const countAudit = (tenantLinkId: string, event: string, since: number) =>
    first<{ total: number }>(
      "SELECT COUNT(*) AS total FROM audit_events WHERE tenant_link_id = ?1 AND event = ?2 AND occurred_at >= ?3",
      tenantLinkId,
      event,
      since,
    ).pipe(Effect.map((row) => row?.total ?? 0));

  const subscriptionsFor = (organizationId: string) =>
    all<{ stripe_subscription_id: string | null; stripe_customer_id: string | null; status: string; plan: string; trial_end: number | null }>(
      "SELECT stripeSubscriptionId AS stripe_subscription_id, stripeCustomerId AS stripe_customer_id, status, plan, trialEnd AS trial_end FROM subscription WHERE referenceId = ?1 ORDER BY id",
      organizationId,
    );

  const subscriptionCustomers = () =>
    all<{ stripe_customer_id: string; reference_id: string }>(
      "SELECT DISTINCT stripeCustomerId AS stripe_customer_id, referenceId AS reference_id FROM subscription WHERE stripeCustomerId IS NOT NULL ORDER BY stripeCustomerId, referenceId",
    );

  const subscriptionRowsFor = (organizationId: string) =>
    all<{ id: string; stripe_customer_id: string | null; stripe_subscription_id: string | null; status: string }>(
      "SELECT id, stripeCustomerId AS stripe_customer_id, stripeSubscriptionId AS stripe_subscription_id, status FROM subscription WHERE referenceId = ?1 ORDER BY id",
      organizationId,
    );

  const setSubscriptionState = (id: string, stripeSubscriptionId: string, status: string) =>
    run("UPDATE subscription SET stripeSubscriptionId = ?2, status = ?3 WHERE id = ?1", id, stripeSubscriptionId, status);

  const organizationsWithActiveLinks = () =>
    all<{ organization_id: string }>("SELECT DISTINCT organization_id FROM tenant_links WHERE status = 'active'").pipe(
      Effect.map((rows) => rows.map((row) => row.organization_id)),
    );

  const organizationsToBill = () =>
    all<{ organization_id: string }>(
      "SELECT organization_id FROM tenant_links WHERE status = 'active' UNION SELECT referenceId AS organization_id FROM subscription WHERE stripeSubscriptionId IS NOT NULL AND status IN ('active', 'trialing', 'past_due') ORDER BY organization_id",
    ).pipe(Effect.map((rows) => rows.map((row) => row.organization_id)));

  const activeLinksOf = (organizationId: string) =>
    all<{ id: string }>("SELECT id FROM tenant_links WHERE organization_id = ?1 AND status = 'active' LIMIT 1", organizationId);

  const rolesForOrigin = (userId: string, origin: string) =>
    all<{ organization_id: string; role: string }>(
      "SELECT DISTINCT m.organizationId AS organization_id, m.role AS role FROM tenant_links tl JOIN member m ON m.organizationId = tl.organization_id WHERE tl.server_origin = ?1 AND m.userId = ?2",
      origin,
      userId,
    );

  const deleteExpiredApprovals = (now: number) =>
    run("DELETE FROM link_approvals WHERE expires_at < ?1 AND link_id IS NULL", now);

  const staleSelfHosted = (cutoff: number) =>
    all<LinkRow>(
      "SELECT * FROM tenant_links WHERE hosted = 0 AND status = 'active' AND last_heartbeat_at IS NULL AND approved_at < ?1",
      cutoff,
    ).pipe(Effect.map((rows) => rows.map(fromLink)));

  const hostedBillableByOrganization = (since: number) =>
    all<{ organization_id: string; billable: number }>(
      "SELECT organization_id, SUM(MAX(active_devices - ?2, 0)) AS billable FROM tenant_links WHERE hosted = 1 AND status = 'active' AND last_heartbeat_at >= ?1 GROUP BY organization_id",
      since,
      FREE_DEVICES_PER_SERVER,
    );

  const activeLinksWithApnsExpiry = () =>
    all<LinkRow>("SELECT * FROM tenant_links WHERE status = 'active' AND apns_expires_at IS NOT NULL").pipe(
      Effect.map((rows) => rows.map(fromLink)),
    );

  const orgAuditCount = (organizationId: string, event: string, since: number) =>
    first<{ total: number }>(
      "SELECT COUNT(*) AS total FROM audit_events WHERE organization_id = ?1 AND event = ?2 AND occurred_at >= ?3",
      organizationId,
      event,
      since,
    ).pipe(Effect.map((row) => row?.total ?? 0));

  const deleteAuditBefore = (cutoff: number) => run("DELETE FROM audit_events WHERE occurred_at < ?1", cutoff);

  const linksOfOriginAndTenant = (origin: string, tenantId: string) =>
    all<LinkRow>("SELECT * FROM tenant_links WHERE server_origin = ?1 AND tenant_id = ?2", origin, tenantId).pipe(
      Effect.map((rows) => rows.map(fromLink)),
    );

  const organizationsFor = (userId: string) =>
    all<{ id: string; name: string; slug: string; role: string }>(
      "SELECT o.id AS id, o.name AS name, o.slug AS slug, m.role AS role FROM member m JOIN organization o ON o.id = m.organizationId WHERE m.userId = ?1 ORDER BY o.name",
      userId,
    ).pipe(
      Effect.map((rows) =>
        rows.map((row) => ({
          organization: { id: row.id, name: row.name, slug: row.slug },
          role: row.role as "owner" | "admin" | "member",
        })),
      ),
    );

  const latestAuditAt = (event: string) =>
    first<{ at: number | null }>("SELECT MAX(occurred_at) AS at FROM audit_events WHERE event = ?1", event).pipe(
      Effect.map((row) => row?.at ?? null),
    );

  return {
    latestAuditAt,
    organizationsFor,
    staleSelfHosted,
    hostedBillableByOrganization,
    activeLinksWithApnsExpiry,
    orgAuditCount,
    deleteAuditBefore,
    linksOfOriginAndTenant,
    linkById,
    linkByKey,
    linksForOrganization,
    insertLinkForApproval,
    setStatus,
    recordHeartbeat,
    setApnsNoticeSent,
    billableDevicesForOrganization,
    approvalById,
    approvalByCodeHash,
    insertApproval,
    setApprovalCode,
    membership,
    membersWithRoles,
    audit,
    countAudit,
    subscriptionsFor,
    subscriptionCustomers,
    subscriptionRowsFor,
    setSubscriptionState,
    organizationsWithActiveLinks,
    organizationsToBill,
    activeLinksOf,
    rolesForOrigin,
    deleteExpiredApprovals,
  } as const;
});

export class LinkStore extends Context.Service<LinkStore, Effect.Success<typeof make>>()("mattrax/services/LinkStore") {
  static readonly layer = Layer.effect(LinkStore, make);
}
