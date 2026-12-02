import { SecurityEventId } from "@mattrax/crypto";
import { and, asc, desc, eq, inArray, isNull, lt } from "drizzle-orm";
import { Effect } from "effect";
import {
  SECURITY_DEFAULT_RETENTION_DAYS,
  SECURITY_LIMITS,
  compareSecuritySeverity,
  deriveSecurityPosture,
  resolveReportedEndpointProduct,
  securityEventDedupeKey,
  securityReportProblem,
} from "@mattrax/enterprise-domain";
import type {
  EndpointSecurityProviderKind,
  ReportedEndpointProduct,
  SecurityAgentProduct,
  SecurityAgentStatus,
  SecurityEventSeverity,
  SecurityReportEvent,
  SecuritySettings,
} from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "./db.ts";
import {
  device,
  securityAgent,
  securityAgentProduct,
  securityEvent,
  securityProvider,
  securitySettings,
} from "./schema.ts";

/**
 * Durable endpoint-security ingestion.
 *
 * This module owns the write path: settings defaults, agent state, deduped
 * detections and the denormalised device columns health reads. It deliberately
 * does not send webhooks, email or make provider API calls; those need the
 * signing secret, mail transport and network policy, and live in
 * @mattrax/enterprise-backend.
 */

type SettingsRow = typeof securitySettings.$inferSelect;
type AgentRow = typeof securityAgent.$inferSelect;

const DAY_MS = 24 * 60 * 60 * 1000;

export const defaultSecuritySettings = (organizationId: string): SettingsRow => ({
  organizationId,
  requireEndpointProtection: false,
  retentionDays: SECURITY_DEFAULT_RETENTION_DAYS,
  notificationEmails: [],
  createdByAccountId: null,
  updatedByAccountId: null,
  createdAt: new Date(0),
  updatedAt: new Date(0),
});

/** Settings with explicit defaults, never a null a caller must interpret. */
export const loadSecuritySettings = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<SettingsRow, unknown> =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select()
      .from(securitySettings)
      .where(eq(securitySettings.organizationId, organizationId))
      .limit(1);

    return row ?? defaultSecuritySettings(organizationId);
  });

/** The API representation, keeping the row's storage shape out of the wire. */
export const securitySettingsInfo = (row: SettingsRow): SecuritySettings => ({
  requireEndpointProtection: row.requireEndpointProtection,
  retentionDays: row.retentionDays,
  notificationEmails: Array.isArray(row.notificationEmails)
    ? row.notificationEmails.filter((email): email is string => typeof email === "string")
    : [],
  updatedAt: row.updatedAt.getTime() > 0 ? row.updatedAt.toISOString() : null,
});

const clampToPast = (date: Date, now: Date): Date => (date.getTime() > now.getTime() ? now : date);

/** A lower bound MySQL can store; an older sample is ignored rather than erroring. */
const mysqlSafe = (date: Date): Date =>
  date.getUTCFullYear() >= 1000 ? date : new Date("1000-01-01T00:00:00.000Z");

export const agentInfo = (agent: AgentRow) => ({
  product: agent.product,
  version: agent.version,
  installed: agent.installed,
  running: agent.running,
  source: agent.source as "mattrax-agent" | "os" | "provider",
  known: agent.known,
  signature: agent.signature,
  lastCheckInAt: agent.lastCheckInAt?.toISOString() ?? null,
  lastDetectionAt: agent.lastDetectionAt?.toISOString() ?? null,
  lastDetectionSeverity: agent.lastDetectionSeverity,
});

const UNKNOWN_PRODUCT_PREFIX = "unknown:";
const NO_PRODUCT_NAME = "No endpoint protection";

/**
 * Which reported product the device-level posture should reflect.
 *
 * A healthy known product wins over an unknown or stopped one, so one stale
 * agent does not hide a running one. A signature mismatch demotes a running
 * product below a verified alternative, and an unknown product never counts as
 * protection.
 */
export const selectPrimaryEndpointProduct = (
  products: ReadonlyArray<ReportedEndpointProduct>,
): ReportedEndpointProduct | null => {
  const score = (product: ReportedEndpointProduct): number => {
    const healthy = product.running && product.signature !== "mismatch" && product.known;

    return (
      (healthy ? 8 : 0) +
      (product.running ? 4 : 0) +
      (product.installed ? 2 : 0) +
      (product.known ? 1 : 0)
    );
  };

  return [...products].sort((left, right) => {
    const difference = score(right) - score(left);

    return difference !== 0 ? difference : left.name.localeCompare(right.name);
  })[0] ?? null;
};

const productKey = (product: ReportedEndpointProduct): string =>
  (product.catalogueId !== null ? product.catalogueId : UNKNOWN_PRODUCT_PREFIX + product.name).slice(
    0,
    80,
  );

const normaliseReportedProducts = (
  products: ReadonlyArray<SecurityAgentProduct>,
): ReadonlyArray<ReportedEndpointProduct> => {
  const seen = new Set<string>();
  const resolved: Array<ReportedEndpointProduct> = [];

  for (const product of products) {
    const normalised = resolveReportedEndpointProduct(product);
    const key = productKey(normalised);

    if (seen.has(key)) continue;

    seen.add(key);
    resolved.push(normalised);
  }

  return resolved;
};

const primaryAgent = (
  products: ReadonlyArray<ReportedEndpointProduct>,
  checkedInAt: Date,
): SecurityAgentStatus => {
  const primary = selectPrimaryEndpointProduct(products);

  if (!primary)
    return {
      product: NO_PRODUCT_NAME,
      installed: false,
      running: false,
      signature: "unknown",
      checkedInAt: checkedInAt.toISOString(),
    };

  return {
    product: primary.name,
    version: primary.version ?? undefined,
    installed: primary.installed,
    running: primary.running,
    signature: primary.signature,
    checkedInAt: checkedInAt.toISOString(),
  };
};

/**
 * Persist one agent state report and its detections.
 *
 * Device identity has already been proved by the caller (device token or a
 * tenant-scoped provider token resolved to a device in the same tenant). The
 * function still filters by organisation on every write so a mismatch cannot
 * cross tenants.
 */
export const recordSecurityReport = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly deviceId: string;
  readonly platform: "apple" | "win" | "android";
  readonly agent: SecurityAgentStatus;
  /**
   * Per-product inventory from a collector. When present it drives the
   * device-level agent state so posture and health reflect the best product,
   * not whichever one happened to be named in the summary. Omitted by provider
   * webhooks, which keep the summary-only contract.
   */
  readonly products?: ReadonlyArray<SecurityAgentProduct>;
  readonly events: ReadonlyArray<SecurityReportEvent>;
  readonly providerId?: string | null;
  readonly providerKind: EndpointSecurityProviderKind;
  readonly now: Date;
}): Effect.Effect<
  {
    readonly accepted: number;
    readonly duplicates: number;
    readonly rejected: number;
    readonly posture: ReturnType<typeof deriveSecurityPosture>["posture"];
  },
  unknown
> =>
  Effect.gen(function* () {
    const now = input.now;
    const checkedInAt = input.agent.checkedInAt
      ? clampToPast(mysqlSafe(new Date(input.agent.checkedInAt)), now)
      : now;
    const reportedProducts =
      input.products === undefined ? null : normaliseReportedProducts(input.products);
    const agentStatus =
      reportedProducts === null ? input.agent : primaryAgent(reportedProducts, checkedInAt);
    const primaryCatalogueId =
      reportedProducts === null
        ? null
        : (selectPrimaryEndpointProduct(reportedProducts)?.catalogueId ?? null);

    const validEvents: Array<{ event: SecurityReportEvent; dedupeKey: string }> = [];
    let rejected = 0;

    for (const event of input.events) {
      if (securityReportProblem({ events: [event] }, now) !== null) {
        rejected += 1;
        continue;
      }

      validEvents.push({
        event,
        dedupeKey: securityEventDedupeKey({
          providerKind: input.providerKind,
          deviceId: input.deviceId,
          event,
        }),
      });
    }

    // A detection newer than the agent's clock still proves the agent spoke to
    // us; use the report receive time as the lower bound for "last check-in".
    const latestEventAt = validEvents.reduce<Date | null>((latest, entry) => {
      const at = new Date(entry.event.occurredAt);

      return latest === null || at > latest ? at : latest;
    }, null);
    const lastCheckInAt =
      latestEventAt && latestEventAt > checkedInAt ? latestEventAt : checkedInAt;

    const existing = yield* input.db
      .select()
      .from(securityAgent)
      .where(eq(securityAgent.deviceId, input.deviceId))
      .limit(1);

    // Keep the most severe detection in the critical window, not merely the
    // last one: a critical hit followed by a benign block must still alert.
    const recentCriticalEvents = validEvents.filter(
      ({ event }) =>
        event.severity === "critical" &&
        now.getTime() - new Date(event.occurredAt).getTime() <=
          SECURITY_LIMITS.criticalDetectionWindowDays * DAY_MS,
    );
    const recentCritical = recentCriticalEvents.length > 0;
    const lastEvent = [...validEvents].sort((left, right) => {
      const severity = compareSecuritySeverity(left.event.severity, right.event.severity);

      if (severity !== 0) return severity;

      return right.event.occurredAt.localeCompare(left.event.occurredAt);
    })[0];
    const previous = existing[0] ?? null;
    const lastDetectionAt = recentCritical
      ? new Date(
          Math.max(
            ...recentCriticalEvents.map(({ event }) => new Date(event.occurredAt).getTime()),
          ),
        )
      : lastEvent
        ? new Date(lastEvent.event.occurredAt)
        : (previous?.lastDetectionAt ?? null);
    const lastDetectionSeverity: SecurityEventSeverity | null = recentCritical
      ? "critical"
      : (lastEvent?.event.severity ?? previous?.lastDetectionSeverity ?? null);

    const agent = {
      deviceId: input.deviceId,
      organizationId: input.organizationId,
      platform: input.platform,
      product: agentStatus.product.trim(),
      version: agentStatus.version?.trim() || null,
      installed: agentStatus.installed,
      running: agentStatus.running,
      source:
        agentStatus.source ??
        (input.providerKind === "mattrax-agent"
          ? ("mattrax-agent" as const)
          : ("provider" as const)),
      catalogueProductId: primaryCatalogueId,
      known: reportedProducts === null || primaryCatalogueId !== null,
      signature: agentStatus.signature ?? "unknown",
      lastCheckInAt: mysqlSafe(lastCheckInAt),
      lastDetectionAt: lastDetectionAt ? mysqlSafe(lastDetectionAt) : null,
      lastDetectionSeverity,
      // Recovery clears the episode guard so a later failure alerts again.
      notifiedUnhealthyAt:
        agentStatus.installed && agentStatus.running && agentStatus.signature !== "mismatch"
          ? null
          : (previous?.notifiedUnhealthyAt ?? null),
      createdAt: previous?.createdAt ?? now,
      updatedAt: now,
    };

    yield* input.db.insert(securityAgent).values(agent).onDuplicateKeyUpdate({ set: agent });

    yield* input.db
      .update(device)
      .set({
        endpointSecurityProduct: agent.product,
        endpointSecurityVersion: agent.version,
        endpointSecurityInstalled: agent.installed,
        endpointSecurityRunning: agent.running,
        endpointSecuritySource: agent.source,
        endpointSecuritySignature: agent.signature,
        endpointSecurityCheckedInAt: agent.lastCheckInAt,
        endpointSecurityLastDetectionAt: agent.lastDetectionAt,
        endpointSecurityLastDetectionSeverity: agent.lastDetectionSeverity,
      })
      .where(and(eq(device.id, input.deviceId), eq(device.organizationId, input.organizationId)));

    if (reportedProducts !== null) {
      yield* input.db
        .delete(securityAgentProduct)
        .where(eq(securityAgentProduct.deviceId, input.deviceId));

      if (reportedProducts.length > 0)
        yield* input.db.insert(securityAgentProduct).values(
          reportedProducts.map((product) => ({
            deviceId: input.deviceId,
            organizationId: input.organizationId,
            productId: productKey(product),
            catalogueProductId: product.catalogueId,
            name: product.name.slice(0, SECURITY_LIMITS.maxProductLength),
            vendor: product.vendor,
            bundleId: product.bundleId,
            executable: product.executable,
            version: product.version,
            installed: product.installed,
            running: product.running,
            teamId: product.teamId,
            signature: product.signature,
            lastSeenAt: now,
            createdAt: now,
            updatedAt: now,
          })),
        );
    }

    let accepted = 0;
    let duplicates = 0;

    if (validEvents.length > 0) {
      const keys = [...new Set(validEvents.map((entry) => entry.dedupeKey))];
      const prior = yield* input.db
        .select({
          id: securityEvent.id,
          dedupeKey: securityEvent.dedupeKey,
          occurrenceCount: securityEvent.occurrenceCount,
        })
        .from(securityEvent)
        .where(
          and(
            eq(securityEvent.organizationId, input.organizationId),
            inArray(securityEvent.dedupeKey, keys),
          ),
        );
      const priorByKey = new Map(prior.map((row) => [row.dedupeKey, row]));

      for (const entry of validEvents) {
        const before = priorByKey.get(entry.dedupeKey);

        if (before) {
          duplicates += 1;
          yield* input.db
            .update(securityEvent)
            .set({
              occurrenceCount: before.occurrenceCount + 1,
              receivedAt: now,
              updatedAt: now,
            })
            .where(
              and(
                eq(securityEvent.id, before.id),
                eq(securityEvent.organizationId, input.organizationId),
              ),
            );
          continue;
        }

        const occurredAt = clampToPast(mysqlSafe(new Date(entry.event.occurredAt)), now);

        yield* input.db.insert(securityEvent).values({
          id: SecurityEventId.make(),
          organizationId: input.organizationId,
          deviceId: input.deviceId,
          providerId: input.providerId ?? null,
          providerKind: input.providerKind,
          dedupeKey: entry.dedupeKey,
          externalId: entry.event.externalId?.trim() || null,
          threatName: entry.event.threatName.trim().slice(0, SECURITY_LIMITS.maxThreatNameLength),
          path: entry.event.path?.trim() || null,
          action: entry.event.action,
          severity: entry.event.severity,
          occurredAt,
          receivedAt: now,
          product:
            entry.event.product?.trim().slice(0, SECURITY_LIMITS.maxProductLength) ?? agent.product,
          productVersion:
            entry.event.productVersion?.trim().slice(0, SECURITY_LIMITS.maxProductVersionLength) ??
            agent.version,
          detail: entry.event.detail?.trim().slice(0, SECURITY_LIMITS.maxDetailLength) || null,
          occurrenceCount: 1,
          notifiedAt: null,
          createdAt: now,
          updatedAt: now,
        });

        priorByKey.set(entry.dedupeKey, {
          id: "pending",
          dedupeKey: entry.dedupeKey,
          occurrenceCount: 1,
        });
        accepted += 1;
      }
    }

    const settings = yield* loadSecuritySettings(input.db, input.organizationId);
    const posture = deriveSecurityPosture({
      agent: agentInfo(agent as AgentRow),
      required: settings.requireEndpointProtection,
      now,
    });

    return { accepted, duplicates, rejected, posture: posture.posture };
  });

/** New detections waiting for webhook/email delivery, oldest first. */
export const pendingSecurityEvents = (
  db: EnterpriseDb,
  limit: number,
): Effect.Effect<Array<typeof securityEvent.$inferSelect>, unknown> =>
  Effect.gen(function* () {
    return yield* db
      .select()
      .from(securityEvent)
      .where(isNull(securityEvent.notifiedAt))
      .orderBy(asc(securityEvent.occurredAt))
      .limit(limit);
  });

/** Mark a detection as delivered after its webhook/email attempts. */
export const markSecurityEventNotified = (
  db: EnterpriseDb,
  id: string,
  at: Date,
): Effect.Effect<unknown, unknown> =>
  db.update(securityEvent).set({ notifiedAt: at, updatedAt: at }).where(eq(securityEvent.id, id));

/** Unhealthy agents waiting for their once-per-episode alert. */
export const pendingUnhealthyAgents = (
  db: EnterpriseDb,
  limit: number,
): Effect.Effect<Array<typeof securityAgent.$inferSelect>, unknown> =>
  Effect.gen(function* () {
    return yield* db
      .select()
      .from(securityAgent)
      .where(isNull(securityAgent.notifiedUnhealthyAt))
      .orderBy(asc(securityAgent.updatedAt))
      .limit(limit);
  });

export const markSecurityAgentNotified = (
  db: EnterpriseDb,
  deviceId: string,
  at: Date,
): Effect.Effect<unknown, unknown> =>
  db
    .update(securityAgent)
    .set({ notifiedUnhealthyAt: at, updatedAt: at })
    .where(eq(securityAgent.deviceId, deviceId));

/**
 * Delete detections older than one tenant's retention window. A tenant with a
 * setting of zero would otherwise keep evidence forever; retention is bounded
 * by the API, so zero is only ever a legacy row and falls back to the default.
 */
export const pruneSecurityEventsForOrganization = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly retentionDays: number;
  readonly now: Date;
  readonly batchSize?: number;
}): Effect.Effect<number, unknown> =>
  Effect.gen(function* () {
    const retentionDays =
      input.retentionDays >= SECURITY_LIMITS.minRetentionDays
        ? input.retentionDays
        : SECURITY_DEFAULT_RETENTION_DAYS;
    const cutoff = new Date(input.now.getTime() - retentionDays * DAY_MS);
    const batchSize = input.batchSize ?? 500;
    let deleted = 0;

    while (true) {
      const rows = yield* input.db
        .select({ id: securityEvent.id })
        .from(securityEvent)
        .where(
          and(
            eq(securityEvent.organizationId, input.organizationId),
            lt(securityEvent.occurredAt, cutoff),
          ),
        )
        .orderBy(asc(securityEvent.occurredAt))
        .limit(batchSize);

      if (rows.length === 0) return deleted;

      yield* input.db.delete(securityEvent).where(
        inArray(
          securityEvent.id,
          rows.map((row) => row.id),
        ),
      );
      deleted += rows.length;

      if (rows.length < batchSize) return deleted;
    }
  });

/** Latest state row for one device, scoped to its tenant. */
export const loadSecurityAgent = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
): Effect.Effect<AgentRow | null, unknown> =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select()
      .from(securityAgent)
      .where(
        and(eq(securityAgent.organizationId, organizationId), eq(securityAgent.deviceId, deviceId)),
      )
      .limit(1);

    return row ?? null;
  });

/** Detections for one device, newest first. */
export const listSecurityEventsForDevice = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
  limit: number = SECURITY_LIMITS.listLimitDefault,
): Effect.Effect<Array<typeof securityEvent.$inferSelect>, unknown> =>
  Effect.gen(function* () {
    return yield* db
      .select()
      .from(securityEvent)
      .where(
        and(eq(securityEvent.organizationId, organizationId), eq(securityEvent.deviceId, deviceId)),
      )
      .orderBy(desc(securityEvent.occurredAt), desc(securityEvent.id))
      .limit(Math.min(Math.max(limit, 1), SECURITY_LIMITS.listLimitMax));
  });

/** Providers scoped to one tenant, oldest first. */
export const loadSecurityProviders = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<Array<typeof securityProvider.$inferSelect>, unknown> =>
  Effect.gen(function* () {
    return yield* db
      .select()
      .from(securityProvider)
      .where(eq(securityProvider.organizationId, organizationId))
      .orderBy(asc(securityProvider.createdAt), asc(securityProvider.id));
  });

/** Products the device last reported, catalogue id first for stable display. */
export const loadSecurityAgentProducts = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
): Effect.Effect<Array<typeof securityAgentProduct.$inferSelect>, unknown> =>
  Effect.gen(function* () {
    return yield* db
      .select()
      .from(securityAgentProduct)
      .where(
        and(
          eq(securityAgentProduct.organizationId, organizationId),
          eq(securityAgentProduct.deviceId, deviceId),
        ),
      )
      .orderBy(asc(securityAgentProduct.name));
  });
