import { AuditId } from "@mattrax/crypto";
import { Cause, Effect, Option, Schema } from "effect";
import { and, eq, gte, inArray } from "drizzle-orm";
import { Db, schema as s } from "@mattrax/enterprise-core";
import { isBuiltInOwnerMember } from "@mattrax/enterprise-identity";
import { loadCredentialHealth } from "../../Device/credentialHealth.ts";
import type { CredentialHealth } from "../../Device/credentialHealth.ts";
import type { EnterpriseDb } from "../../schema.ts";

/**
 * A tenant owner/admin recipient. Shared by credential-expiry notifications
 * and onboarding email so both apply the same built-in-role and disabled-user
 * rules.
 */
export type CredentialAlertRecipient = {
  readonly userId: string;
  readonly name: string;
  readonly email: string;
  readonly role: string;
  /** `undefined` for callers that only construct notification payloads. */
  readonly emailVerified?: boolean;
};

/**
 * Everything a host needs to notify a tenant about an expiring credential.
 * Recipients are tenant-scoped, deduplicated by email and exclude disabled
 * accounts. They may be empty (for example a tenant without an owner), in
 * which case the host can log instead of sending.
 */
export type CredentialExpiryNotification = {
  readonly organizationId: string;
  readonly organizationName: string;
  readonly threshold: CredentialAlertThreshold;
  readonly health: CredentialHealth;
  /** UTC-date bucket used to dedupe alerts, e.g. `2026-11-10`. */
  readonly day: string;
  readonly recipients: ReadonlyArray<CredentialAlertRecipient>;
};

/**
 * Notification hook. It is deliberately optional: maintenance must stay safe
 * (and useful for self-hosted deployments and tests) when no transport is
 * configured. Failures are logged and swallowed by the sweep.
 */
export type CredentialExpiryNotifier = (
  notification: CredentialExpiryNotification,
) => Effect.Effect<void, unknown, Db>;

const id = () => AuditId.make();

/** Audit action recorded once per organisation per threshold per day. */
export const CREDENTIAL_ALERT_ACTION = "credentials.expiry_warning";

export type CredentialAlertThreshold = "expired" | "7d" | "30d";

/** UTC-date bucket used to dedupe credential alerts, e.g. `2026-11-10`. */
export const credentialAlertDay = (now: Date): string => now.toISOString().slice(0, 10);

/** Start of the UTC day, so date-bucket alerts do not drift across midnight. */
export const startOfUtcDay = (now: Date): Date =>
  new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate()));

const alertThreshold = (health: CredentialHealth): CredentialAlertThreshold | null => {
  const credentials = [health.apns, health.scepCa];

  if (credentials.some((credential) => credential.level === "expired")) return "expired";

  if (credentials.some((credential) => credential.level === "critical")) return "7d";

  if (credentials.some((credential) => credential.level === "warning")) return "30d";

  return null;
};

const CredentialAlertThresholdSchema = Schema.Literals(["expired", "7d", "30d"]);

const CredentialAlertMetadata = Schema.Struct({
  threshold: Schema.optional(CredentialAlertThresholdSchema),
});

const thresholdFromMetadata = (
  metadata: Schema.Json | null | undefined,
): CredentialAlertThreshold | null => {
  const decoded = Option.getOrUndefined(
    Schema.decodeUnknownOption(CredentialAlertMetadata)(metadata),
  );

  return decoded?.threshold ?? null;
};

const hasAdminRole = (role: string): boolean =>
  role
    .split(",")
    .map((part) => part.trim())
    .includes("admin");

/**
 * An owner/admin derived only from built-in roles. `isBuiltInOwnerMember`
 * enforces the custom-role exclusion for owner authority; the admin branch
 * keeps the existing expiry-notification reach.
 */
const isBuiltInManager = (member: {
  readonly role: string;
  readonly customRoleId?: string | null;
}): boolean =>
  isBuiltInOwnerMember(member) || (member.customRoleId == null && hasAdminRole(member.role));

/**
 * Load the tenant's owner/admin recipients for an expiry notification.
 *
 * Roles are comma-separated (`owner,admin`), so the filter runs in application
 * code rather than as an `IN` predicate that would miss combined roles. Owner
 * authority only comes from a built-in role on a membership without a custom
 * role, matching RBAC. The member and user reads are both tenant/user scoped;
 * disabled users are skipped and recipients are deduplicated by email address.
 */
export const loadTenantAdminRecipients = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<CredentialAlertRecipient[], unknown> =>
  Effect.gen(function* () {
    const memberRows = yield* db
      .select()
      .from(s.member)
      .where(eq(s.member.organizationId, organizationId));

    const members = memberRows.map((row) =>
      Schema.decodeUnknownSync(
        Schema.Struct({
          accountId: Schema.String,
          role: Schema.String,
          customRoleId: Schema.optional(Schema.NullOr(Schema.String)),
        }),
      )(row),
    );

    const roles = new Map<string, string>();

    for (const member of members) {
      // A custom role is authoritative. Its legacy built-in string must not
      // leak notifications to a delegated member, and owner authority must be
      // the built-in role rather than a custom-role delegation.
      if (!isBuiltInManager(member)) continue;
      roles.set(member.accountId, member.role);
    }

    if (roles.size === 0) return [];

    const userRows = yield* db
      .select()
      .from(s.account)
      .where(inArray(s.account.id, [...roles.keys()]));

    const users = userRows.map((row) =>
      Schema.decodeUnknownSync(
        Schema.Struct({
          id: Schema.String,
          name: Schema.String,
          email: Schema.String,
          disabled: Schema.Boolean,
          emailVerified: Schema.optional(Schema.Boolean),
        }),
      )(row),
    );

    const seen = new Set<string>();
    const recipients: CredentialAlertRecipient[] = [];

    for (const user of users) {
      if (user.disabled) continue;
      const email = user.email.trim();
      const key = email.toLowerCase();

      if (!email || seen.has(key)) continue;
      seen.add(key);
      recipients.push({
        userId: user.id,
        name: user.name,
        email,
        role: roles.get(user.id) ?? "",
        emailVerified: user.emailVerified === true,
      });
    }

    return recipients.sort((left, right) => left.email.localeCompare(right.email));
  });

/** Backwards-compatible name used by credential-expiry notifications. */
export const loadCredentialAlertRecipients = loadTenantAdminRecipients;

export type CredentialAlertSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /** Disable credential-expiry alerts (for example in tests). Defaults to true. */
  readonly credentialAlerts?: boolean;
  /** Application secret used to read sealed credential certificates. */
  readonly authSecret?: string;
  /**
   * Optional delivery hook for new credential-expiry alerts. Called once per
   * tenant/threshold/day, after the deduped audit event is written. Without it
   * the sweep still records the audit event and sends nothing.
   */
  readonly notifyCredentialExpiry?: CredentialExpiryNotifier;
};

export type CredentialAlertSweepResult = {
  /** Credential expiry audit events written this run. */
  readonly credentialAlerts: number;
};

/**
 * Credential expiry warnings. APNs and SCEP CA expiries are otherwise only
 * visible on one settings page, so write one audit event per organisation per
 * threshold per UTC day. The audit trail itself is the dedupe store, which
 * avoids a dedicated alert table. The lookup is scoped to one organisation and
 * the current day so it can use the `(organization_id, action)` /
 * `(organization_id, created_at)` indexes instead of scanning every tenant's
 * alert history. A new alert is also handed to the optional notifier; delivery
 * never affects the run.
 */
export const runCredentialAlertSweep = (
  options: CredentialAlertSweepOptions = {},
): Effect.Effect<CredentialAlertSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = { credentialAlerts: 0 };

    if (options.credentialAlerts === false) return result;

    const alertDay = credentialAlertDay(now);
    const alertCutoff = startOfUtcDay(now);

    const organizationRows = yield* db
      .select({ id: s.organization.id, name: s.organization.name })
      .from(s.organization);

    const organizations = organizationRows.map((row) =>
      Schema.decodeUnknownSync(Schema.Struct({ id: Schema.String, name: Schema.String }))(row),
    );

    for (const organization of organizations) {
      const existingAlerts = yield* db
        .select()
        .from(s.auditLog)
        .where(
          and(
            eq(s.auditLog.organizationId, organization.id),
            eq(s.auditLog.action, CREDENTIAL_ALERT_ACTION),
            gte(s.auditLog.createdAt, alertCutoff),
          ),
        );

      const alerted = new Set<string>();

      for (const entry of existingAlerts) {
        const createdAt =
          entry.createdAt instanceof Date ? entry.createdAt : new Date(entry.createdAt);

        if (Number.isNaN(createdAt.getTime()) || createdAt < alertCutoff) continue;

        const metadata = Option.getOrUndefined(
          Schema.decodeUnknownOption(Schema.Json)(entry.metadata),
        );

        const threshold = thresholdFromMetadata(metadata);

        if (threshold) alerted.add(threshold);
      }

      const health = yield* loadCredentialHealth(db, organization.id, now, {
        authSecret: options.authSecret,
      });

      const threshold = alertThreshold(health);

      if (!threshold || alerted.has(threshold)) continue;
      yield* db.insert(s.auditLog).values({
        id: id(),
        organizationId: organization.id,
        actorAccountId: null,
        actorEmail: null,
        actorType: "system",
        category: "system",
        action: CREDENTIAL_ALERT_ACTION,
        targetType: "organization",
        targetId: organization.id,
        metadata: {
          threshold,
          day: alertDay,
          apns: health.apns,
          scepCa: health.scepCa,
          deviceCertificates: health.deviceCertificates,
          serverCertificate: health.serverCertificate,
        },
        createdAt: now,
      });
      result.credentialAlerts += 1;

      if (options.notifyCredentialExpiry) {
        const recipients = yield* loadCredentialAlertRecipients(db, organization.id);

        const notification: CredentialExpiryNotification = {
          organizationId: organization.id,
          organizationName: organization.name,
          threshold,
          health,
          day: alertDay,
          recipients,
        };

        // A notification transport is best-effort: log and keep going so a
        // mail outage cannot abort the rest of maintenance.
        yield* Effect.suspend(() => options.notifyCredentialExpiry!(notification)).pipe(
          Effect.catchCause((cause) =>
            Cause.hasInterrupts(cause)
              ? Effect.failCause(cause)
              : Effect.logError("Credential expiry notification failed", {
                  organizationId: organization.id,
                  threshold,
                  cause,
                }),
          ),
        );
      }
    }

    return result;
  });
