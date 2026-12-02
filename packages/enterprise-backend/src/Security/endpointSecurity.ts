import { SecurityProviderId, sealSecret } from "@mattrax/crypto";
import { and, desc, eq, inArray } from "drizzle-orm";
import { Effect } from "effect";
import type { HttpClient } from "effect/http";
import { DEFAULT_EMAIL_FROM } from "@mattrax/email";
import type { EmailTransport } from "@mattrax/email";
import { dispatchWebhookEvent } from "@mattrax/mdm-core";
import {
  SECURITY_LIMITS,
  deriveSecurityPosture,
  securityAgentProductsProblem,
  normalizeNotificationEmails,
  securityAgentStatusProblem,
  securityPlatformCapability,
  securityPollUrlProblem,
  securityProviderIsStale,
  securityReportProblem,
  securitySettingsProblem,
} from "@mattrax/enterprise-domain";
import type {
  CreateSecurityProviderRequest,
  DeviceSecurityResponse,
  PatchSecurityProviderRequest,
  PatchSecuritySettingsRequest,
  SecurityEventInfo,
  SecurityEventListResponse,
  SecurityFleetCounts,
  SecurityIngestRequest,
  SecurityOverviewResponse,
  SecurityAgentProductInfo,
  SecurityProviderInfo,
  SecuritySettings,
} from "@mattrax/enterprise-domain";
import {
  defaultSecuritySettings,
  listSecurityEventsForDevice,
  loadSecurityAgent,
  loadSecurityAgentProducts,
  loadSecurityProviders,
  loadSecuritySettings,
  markSecurityAgentNotified,
  markSecurityEventNotified,
  pendingSecurityEvents,
  pendingUnhealthyAgents,
  recordSecurityReport,
  securitySettingsInfo,
} from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "../schema.ts";
import { schema as s } from "../schema.ts";
import { securityThreatEmail, securityAgentUnhealthyEmail } from "../Mail/securityEmail.ts";
import { sendTransactionalEmail } from "../Mail/emailOutbox.ts";

/** Reading, configuring and notifying endpoint security. */

type ProviderRow = typeof s.securityProvider.$inferSelect;
type AgentRow = typeof s.securityAgent.$inferSelect;
type EventRow = typeof s.securityEvent.$inferSelect;
type DeviceRow = typeof s.device.$inferSelect;

/**
 * Drizzle's Effect driver returns Effects in production while the in-memory
 * test database exposes the same builders as iterators. Wrapping lets
 * `Effect.all` use either runtime without complaining.
 */
const queryEffect = <A, E, R>(builder: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.gen(function* () {
    return yield* builder;
  });

const iso = (value: Date | null | undefined): string | null =>
  value == null ? null : value.toISOString();

const sha256Hex = async (value: string): Promise<string> => {
  const bytes = new TextEncoder().encode(value);
  const digest = await crypto.subtle.digest("SHA-256", bytes);

  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
};

const randomIngestToken = (): string => {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return `secwh_${btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "")}`;
};

const randomSuffix = (value: string) => value.slice(-4);

export const securityProviderInfo = (
  row: ProviderRow,
  now: Date = new Date(),
): SecurityProviderInfo => {
  const enabled = row.enabled;
  const stale = row.lastReportAt == null || securityProviderIsStale(row.lastReportAt, now);
  const status = !enabled ? "disabled" : stale ? "warning" : "active";

  return {
    id: row.id,
    kind: row.kind,
    name: row.name,
    status,
    credentialConfigured: row.credentialSealed != null,
    credentialSuffix: row.credentialSuffix,
    webhookConfigured: row.ingestTokenHash != null,
    pollConfigured: row.pollUrl != null,
    lastReportAt: iso(row.lastReportAt),
    lastError: row.lastError,
    createdAt: row.createdAt.toISOString(),
    updatedAt: row.updatedAt.toISOString(),
  };
};

const eventInfo = (row: EventRow, deviceName: string): SecurityEventInfo => ({
  id: row.id,
  deviceId: row.deviceId,
  deviceName,
  providerId: row.providerId,
  providerKind: row.providerKind,
  threatName: row.threatName,
  path: row.path,
  action: row.action,
  severity: row.severity,
  occurredAt: row.occurredAt.toISOString(),
  receivedAt: row.receivedAt.toISOString(),
  product: row.product,
  productVersion: row.productVersion,
  detail: row.detail,
  occurrenceCount: row.occurrenceCount,
});

/** Load the current settings or the explicit defaults. */
export const getSecuritySettings = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<SecuritySettings, unknown> =>
  Effect.map(loadSecuritySettings(db, organizationId), securitySettingsInfo);

export const updateSecuritySettings = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly accountId: string | null;
  readonly payload: PatchSecuritySettingsRequest;
  readonly now: Date;
}): Effect.Effect<
  { readonly ok: true; readonly settings: SecuritySettings } | { readonly problem: string },
  unknown
> =>
  Effect.gen(function* () {
    const problem = securitySettingsProblem(input.payload);

    if (problem) return { problem };

    const existing = yield* loadSecuritySettings(input.db, input.organizationId);
    const retentionDays =
      input.payload.retentionDays === undefined
        ? existing.retentionDays
        : input.payload.retentionDays;
    const requireEndpointProtection =
      input.payload.requireEndpointProtection === undefined
        ? existing.requireEndpointProtection
        : input.payload.requireEndpointProtection;
    const notificationEmails =
      input.payload.notificationEmails === undefined
        ? (existing.notificationEmails ?? [])
        : normalizeNotificationEmails(input.payload.notificationEmails);

    const row = {
      organizationId: input.organizationId,
      requireEndpointProtection,
      retentionDays,
      notificationEmails: [...notificationEmails],
      createdByAccountId: existing.createdByAccountId ?? input.accountId,
      updatedByAccountId: input.accountId,
      createdAt: existing.createdAt,
      updatedAt: input.now,
    };

    yield* input.db
      .insert(s.securitySettings)
      .values(row)
      .onDuplicateKeyUpdate({
        set: {
          requireEndpointProtection,
          retentionDays,
          notificationEmails: [...notificationEmails],
          updatedByAccountId: input.accountId,
          updatedAt: input.now,
        },
      });

    return {
      ok: true,
      settings: securitySettingsInfo(row as typeof s.securitySettings.$inferSelect),
    };
  });

const providerProblem = (input: {
  readonly name: string;
  readonly pollUrl?: string | null;
  readonly credential?: string | null;
}): string | null => {
  const name = input.name.trim();

  if (name === "") return "A provider name is required";
  if (new TextEncoder().encode(name).length > 120) return "The provider name is too long";
  const pollProblem = securityPollUrlProblem(input.pollUrl ?? null);

  if (pollProblem) return pollProblem;
  if (
    input.credential !== undefined &&
    input.credential !== null &&
    input.credential.length > 8_192
  )
    return "The credential is too long";

  return null;
};

export const createSecurityProvider = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly accountId: string | null;
  readonly authSecret?: string;
  readonly payload: CreateSecurityProviderRequest;
  readonly now: Date;
}): Effect.Effect<
  { readonly id: string; readonly ingestToken?: string } | { readonly problem: string },
  unknown
> =>
  Effect.gen(function* () {
    const problem = providerProblem(input.payload);

    if (problem) return { problem };

    const existing = yield* loadSecurityProviders(input.db, input.organizationId);

    if (existing.length >= SECURITY_LIMITS.maxProvidersPerTenant)
      return {
        problem: `A tenant can have at most ${SECURITY_LIMITS.maxProvidersPerTenant} endpoint-security providers`,
      };

    const credential = input.payload.credential?.trim();
    const authSecret = input.authSecret;
    const sealed =
      credential && authSecret
        ? yield* Effect.tryPromise({
            try: () => sealSecret(authSecret, credential),
            catch: (cause) => cause,
          })
        : null;
    // A webhook token is always generated for provider kinds that post events;
    // the plaintext is returned once, the database keeps only its digest.
    const ingestToken = input.payload.kind === "mattrax-agent" ? null : randomIngestToken();
    const id = SecurityProviderId.make();
    const ingestTokenHash = ingestToken
      ? yield* Effect.promise(() => sha256Hex(ingestToken))
      : null;

    yield* input.db.insert(s.securityProvider).values({
      id,
      organizationId: input.organizationId,
      kind: input.payload.kind,
      name: input.payload.name.trim(),
      status: "active",
      credentialSealed: sealed,
      credentialSuffix: credential ? randomSuffix(credential) : null,
      ingestTokenHash,
      ingestTokenSuffix: ingestToken ? randomSuffix(ingestToken) : null,
      pollUrl: input.payload.pollUrl?.trim() || null,
      lastReportAt: null,
      lastError: null,
      enabled: true,
      createdByAccountId: input.accountId,
      createdAt: input.now,
      updatedAt: input.now,
    });

    return ingestToken ? { id, ingestToken } : { id };
  });

export const updateSecurityProvider = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly providerId: string;
  readonly accountId: string | null;
  readonly authSecret?: string;
  readonly payload: PatchSecurityProviderRequest;
  readonly now: Date;
}): Effect.Effect<
  { readonly status: "ok" } | { readonly notFound: true } | { readonly problem: string },
  unknown
> =>
  Effect.gen(function* () {
    const [before] = yield* input.db
      .select()
      .from(s.securityProvider)
      .where(
        and(
          eq(s.securityProvider.id, input.providerId),
          eq(s.securityProvider.organizationId, input.organizationId),
        ),
      )
      .limit(1);

    if (!before) return { notFound: true as const };

    const name = input.payload.name?.trim() ?? before.name;
    const problem = providerProblem({
      name,
      pollUrl: input.payload.pollUrl === undefined ? before.pollUrl : input.payload.pollUrl,
      credential:
        input.payload.credential === undefined ? undefined : (input.payload.credential ?? null),
    });

    if (problem) return { problem };

    const credential =
      input.payload.credential === undefined ? undefined : input.payload.credential?.trim() || null;
    const authSecret = input.authSecret;
    const sealed =
      credential && authSecret
        ? yield* Effect.tryPromise({
            try: () => sealSecret(authSecret, credential),
            catch: (cause) => cause,
          })
        : credential === null
          ? null
          : before.credentialSealed;

    yield* input.db
      .update(s.securityProvider)
      .set({
        name,
        credentialSealed: sealed,
        credentialSuffix:
          credential === null
            ? null
            : credential
              ? randomSuffix(credential)
              : before.credentialSuffix,
        pollUrl:
          input.payload.pollUrl === undefined
            ? before.pollUrl
            : input.payload.pollUrl?.trim() || null,
        enabled: input.payload.enabled ?? before.enabled,
        updatedAt: input.now,
      })
      .where(
        and(
          eq(s.securityProvider.id, input.providerId),
          eq(s.securityProvider.organizationId, input.organizationId),
        ),
      );

    return { status: "ok" as const };
  });

export const deleteSecurityProvider = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly providerId: string;
}): Effect.Effect<{ readonly deleted: boolean }, unknown> =>
  Effect.gen(function* () {
    const [before] = yield* input.db
      .select({ id: s.securityProvider.id })
      .from(s.securityProvider)
      .where(
        and(
          eq(s.securityProvider.id, input.providerId),
          eq(s.securityProvider.organizationId, input.organizationId),
        ),
      )
      .limit(1);

    if (!before) return { deleted: false };

    yield* input.db
      .delete(s.securityProvider)
      .where(
        and(
          eq(s.securityProvider.id, input.providerId),
          eq(s.securityProvider.organizationId, input.organizationId),
        ),
      );

    return { deleted: true };
  });

/** The agent row plus the platform's honest capability statement. */
export const securityAgentInfoFor = (agent: AgentRow | null) =>
  agent == null
    ? null
    : {
        product: agent.product,
        version: agent.version,
        installed: agent.installed,
        running: agent.running,
        source: agent.source,
        known: agent.known,
        signature: agent.signature,
        lastCheckInAt: iso(agent.lastCheckInAt),
        lastDetectionAt: iso(agent.lastDetectionAt),
        lastDetectionSeverity: agent.lastDetectionSeverity,
      };

type ProductRow = typeof s.securityAgentProduct.$inferSelect;

export const securityAgentProductInfo = (row: ProductRow): SecurityAgentProductInfo => ({
  catalogueId: row.catalogueProductId,
  known: row.catalogueProductId !== null,
  name: row.name,
  vendor: row.vendor,
  version: row.version,
  bundleId: row.bundleId,
  executable: row.executable,
  installed: row.installed,
  running: row.running,
  teamId: row.teamId,
  signature: row.signature,
});

/** One device's security card. */
export const deviceSecurity = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly deviceId: string;
  readonly now: Date;
}): Effect.Effect<DeviceSecurityResponse | null, unknown> =>
  Effect.gen(function* () {
    const [device] = yield* input.db
      .select()
      .from(s.device)
      .where(
        and(eq(s.device.id, input.deviceId), eq(s.device.organizationId, input.organizationId)),
      )
      .limit(1);

    if (!device) return null;

    const [settings, agent, products, events] = yield* Effect.all(
      [
        loadSecuritySettings(input.db, input.organizationId),
        loadSecurityAgent(input.db, input.organizationId, input.deviceId),
        loadSecurityAgentProducts(input.db, input.organizationId, input.deviceId),
        listSecurityEventsForDevice(input.db, input.organizationId, input.deviceId, 20),
      ],
      { concurrency: "unbounded" },
    );
    const info = securityAgentInfoFor(agent);
    const posture = deriveSecurityPosture({
      agent: info,
      required: settings.requireEndpointProtection,
      now: input.now,
    });
    const capability = securityPlatformCapability(
      device.proto === "win" ? "win" : device.proto === "android" ? "android" : "apple",
    );

    return {
      deviceId: device.id,
      deviceName: device.name,
      platform: device.proto,
      capability: capability.label,
      capabilityDetail: capability.detail,
      required: settings.requireEndpointProtection,
      posture: posture.posture,
      postureDetail: posture.detail,
      agent: info,
      products: products.map(securityAgentProductInfo),
      events: events.map((event) => eventInfo(event, device.name)),
    };
  });

export const listSecurityEvents = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly severity?: string;
  readonly action?: string;
  readonly deviceId?: string;
  readonly limit?: number;
}): Effect.Effect<SecurityEventListResponse, unknown> =>
  Effect.gen(function* () {
    const conditions = [eq(s.securityEvent.organizationId, input.organizationId)];

    if (input.severity) conditions.push(eq(s.securityEvent.severity, input.severity as never));
    if (input.action) conditions.push(eq(s.securityEvent.action, input.action as never));
    if (input.deviceId) conditions.push(eq(s.securityEvent.deviceId, input.deviceId));

    const limit = Math.min(
      Math.max(Math.trunc(input.limit ?? SECURITY_LIMITS.listLimitDefault), 1),
      SECURITY_LIMITS.listLimitMax,
    );
    const rows = yield* input.db
      .select()
      .from(s.securityEvent)
      .where(and(...conditions))
      .orderBy(desc(s.securityEvent.occurredAt), desc(s.securityEvent.id))
      .limit(limit + 1);
    const truncated = rows.length > limit;
    const page = truncated ? rows.slice(0, limit) : rows;
    const deviceIds = [...new Set(page.map((row) => row.deviceId))];
    const devices =
      deviceIds.length === 0
        ? []
        : yield* input.db
            .select({ id: s.device.id, name: s.device.name })
            .from(s.device)
            .where(
              and(
                eq(s.device.organizationId, input.organizationId),
                inArray(s.device.id, deviceIds),
              ),
            );
    const nameById = new Map(devices.map((device) => [device.id, device.name]));

    return {
      events: page.map((row) => eventInfo(row, nameById.get(row.deviceId) ?? row.deviceId)),
      truncated,
    };
  });

type MutableCounts = { -readonly [K in keyof SecurityFleetCounts]: SecurityFleetCounts[K] };

const emptyCounts = (): MutableCounts => ({
  total: 0,
  protected: 0,
  unprotected: 0,
  notReporting: 0,
  stopped: 0,
  missing: 0,
  unverified: 0,
  threat: 0,
  criticalDetections: 0,
});

/** Fleet view: counts, unprotected devices, providers and recent detections. */
export const securityOverview = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly now: Date;
}): Effect.Effect<SecurityOverviewResponse, unknown> =>
  Effect.gen(function* () {
    const [settings, providers, devices, agents, recent] = yield* Effect.all(
      [
        loadSecuritySettings(input.db, input.organizationId),
        loadSecurityProviders(input.db, input.organizationId),
        queryEffect(
          input.db
            .select()
            .from(s.device)
            .where(
              and(
                eq(s.device.organizationId, input.organizationId),
                eq(s.device.status, "enrolled"),
              ),
            ),
        ),
        queryEffect(
          input.db
            .select()
            .from(s.securityAgent)
            .where(eq(s.securityAgent.organizationId, input.organizationId)),
        ),
        listSecurityEvents({ db: input.db, organizationId: input.organizationId, limit: 20 }),
      ],
      { concurrency: "unbounded" },
    );

    const agentByDevice = new Map(agents.map((agent) => [agent.deviceId, agent]));
    const counts = emptyCounts();
    const unprotected: Array<{
      id: string;
      name: string;
      platform: string;
      posture: "protected" | "not_reporting" | "stopped" | "missing" | "unverified" | "threat";
      lastCheckInAt: string | null;
    }> = [];

    for (const device of devices) {
      counts.total += 1;
      const agent = agentByDevice.get(device.id) ?? null;
      const posture = deriveSecurityPosture({
        agent: securityAgentInfoFor(agent),
        required: settings.requireEndpointProtection,
        now: input.now,
      });

      if (posture.posture === "protected") {
        counts.protected += 1;
        continue;
      }

      counts.unprotected += 1;

      if (posture.posture === "not_reporting") counts.notReporting += 1;
      else if (posture.posture === "stopped") counts.stopped += 1;
      else if (posture.posture === "missing") counts.missing += 1;
      else if (posture.posture === "unverified") counts.unverified += 1;
      else if (posture.posture === "threat") counts.threat += 1;

      if (unprotected.length < 50)
        unprotected.push({
          id: device.id,
          name: device.name,
          platform: device.proto,
          posture: posture.posture,
          lastCheckInAt: iso(agent?.lastCheckInAt ?? null),
        });
    }

    const critical = yield* input.db
      .select({ id: s.securityEvent.id })
      .from(s.securityEvent)
      .where(
        and(
          eq(s.securityEvent.organizationId, input.organizationId),
          eq(s.securityEvent.severity, "critical"),
        ),
      );

    counts.criticalDetections = critical.length;

    return {
      settings: securitySettingsInfo(settings),
      providers: providers.map((provider) => securityProviderInfo(provider, input.now)),
      counts,
      unprotectedDevices: unprotected,
      recentEvents: recent.events,
    };
  });

export type SecurityIngestOutcome =
  | {
      readonly ok: true;
      readonly accepted: number;
      readonly duplicates: number;
      readonly rejected: number;
    }
  | { readonly ok: false; readonly reason: string };

const resolveIngestDevice = (
  db: EnterpriseDb,
  organizationId: string,
  payload: SecurityIngestRequest,
): Effect.Effect<DeviceRow | null, unknown> =>
  Effect.gen(function* () {
    if (payload.deviceId) {
      const [device] = yield* db
        .select()
        .from(s.device)
        .where(
          and(
            eq(s.device.id, payload.deviceId),
            eq(s.device.organizationId, organizationId),
            eq(s.device.status, "enrolled"),
          ),
        )
        .limit(1);

      return device ?? null;
    }

    if (payload.serial) {
      const [device] = yield* db
        .select()
        .from(s.device)
        .where(
          and(
            eq(s.device.serial, payload.serial.trim()),
            eq(s.device.organizationId, organizationId),
            eq(s.device.status, "enrolled"),
          ),
        )
        .limit(1);

      return device ?? null;
    }

    return null;
  });

/** Ingest a provider webhook authenticated by its per-provider bearer token. */
export const ingestSecurityWebhook = (input: {
  readonly db: EnterpriseDb;
  readonly token: string;
  readonly payload: SecurityIngestRequest;
  readonly now: Date;
}): Effect.Effect<SecurityIngestOutcome, unknown> =>
  Effect.gen(function* () {
    const hash = yield* Effect.promise(() => sha256Hex(input.token));
    const [provider] = yield* input.db
      .select()
      .from(s.securityProvider)
      .where(eq(s.securityProvider.ingestTokenHash, hash))
      .limit(1);

    if (!provider || !provider.enabled) return { ok: false, reason: "invalid_token" };

    if (input.payload.events.length > SECURITY_LIMITS.maxEventsPerReport)
      return { ok: false, reason: "too_many_events" };

    const reportProblem = securityReportProblem(input.payload, input.now);

    if (reportProblem) return { ok: false, reason: reportProblem };
    const agentProblem = input.payload.agent
      ? securityAgentStatusProblem(input.payload.agent, input.now)
      : null;

    if (agentProblem) return { ok: false, reason: agentProblem };

    const device = yield* resolveIngestDevice(input.db, provider.organizationId, input.payload);

    if (!device) return { ok: false, reason: "device_not_found" };

    const productsProblem = securityAgentProductsProblem(input.payload.products ?? []);

    if (productsProblem) return { ok: false, reason: productsProblem };

    const result = yield* recordSecurityReport({
      db: input.db,
      organizationId: provider.organizationId,
      deviceId: device.id,
      platform: device.proto,
      // Omitted when the provider sends detections only. The core leaves the
      // collector's agent row and signature evidence untouched in that case.
      agent: input.payload.agent,
      products: input.payload.products,
      events: input.payload.events,
      providerId: provider.id,
      providerKind: provider.kind,
      now: input.now,
    });

    yield* input.db
      .update(s.securityProvider)
      .set({
        lastReportAt: input.now,
        lastError: null,
        status: "active",
        updatedAt: input.now,
      })
      .where(eq(s.securityProvider.id, provider.id));

    return {
      ok: true,
      accepted: result.accepted,
      duplicates: result.duplicates,
      rejected: result.rejected,
    };
  });

/**
 * Turn newly ingested detections and unhealthy agents into webhooks and
 * optional email. Both writes are best-effort from the device's perspective;
 * a failed delivery is retried by the next sweep because the row is only
 * marked notified after the dispatch attempt.
 */
export const notifySecuritySignals = (input: {
  readonly db: EnterpriseDb;
  readonly authSecret?: string;
  readonly email?: EmailTransport;
  readonly now?: Date;
  readonly limit?: number;
}): Effect.Effect<
  { readonly detections: number; readonly unhealthy: number },
  unknown,
  HttpClient.HttpClient
> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const limit = input.limit ?? 50;
    const [events, agents] = yield* Effect.all(
      [pendingSecurityEvents(input.db, limit), pendingUnhealthyAgents(input.db, limit)],
      { concurrency: "unbounded" },
    );
    const organizationIds = [
      ...new Set([
        ...events.map((event) => event.organizationId),
        ...agents.map((agent) => agent.organizationId),
      ]),
    ];
    const settingsRows =
      organizationIds.length === 0
        ? []
        : yield* input.db
            .select()
            .from(s.securitySettings)
            .where(inArray(s.securitySettings.organizationId, organizationIds));
    const settingsByOrg = new Map(settingsRows.map((row) => [row.organizationId, row]));
    const deviceIds = [
      ...new Set([
        ...events.map((event) => event.deviceId),
        ...agents.map((agent) => agent.deviceId),
      ]),
    ];
    const devices =
      deviceIds.length === 0
        ? []
        : yield* input.db
            .select({
              id: s.device.id,
              name: s.device.name,
              organizationId: s.device.organizationId,
            })
            .from(s.device)
            .where(inArray(s.device.id, deviceIds));
    const deviceById = new Map(devices.map((device) => [device.id, device]));
    const organizations =
      organizationIds.length === 0
        ? []
        : yield* input.db
            .select({
              id: s.organization.id,
              name: s.organization.name,
              displayName: s.organization.displayName,
              supportEmail: s.organization.supportEmail,
            })
            .from(s.organization)
            .where(inArray(s.organization.id, organizationIds));
    const organizationById = new Map(organizations.map((org) => [org.id, org]));
    let detections = 0;
    let unhealthy = 0;

    for (const event of events) {
      const device = deviceById.get(event.deviceId);
      const settings =
        settingsByOrg.get(event.organizationId) ?? defaultSecuritySettings(event.organizationId);
      const organization = organizationById.get(event.organizationId);
      const tenantName = organization?.displayName || organization?.name || "Mattrax";

      if (device) {
        yield* dispatchWebhookEvent(
          input.db,
          {
            organizationId: event.organizationId,
            type: "security.threat_detected",
            data: {
              eventId: event.id,
              deviceId: device.id,
              deviceName: device.name,
              threatName: event.threatName,
              severity: event.severity,
              action: event.action,
              occurredAt: event.occurredAt.toISOString(),
              providerKind: event.providerKind,
              product: event.product,
              productVersion: event.productVersion,
            },
          },
          { authSecret: input.authSecret, now },
        );

        const recipients = settings.notificationEmails ?? [];

        if (input.email && recipients.length > 0) {
          const message = securityThreatEmail({
            tenantName,
            deviceName: device.name,
            deviceId: device.id,
            threatName: event.threatName,
            severity: event.severity,
            action: event.action,
            occurredAt: event.occurredAt,
            product: event.product,
            detail: event.detail,
            supportEmail: organization?.supportEmail ?? null,
          });

          yield* Effect.forEach(
            recipients,
            (recipient) =>
              sendTransactionalEmail({
                db: input.db,
                email: input.email!,
                template: "security_threat_detected",
                recipient,
                organizationId: event.organizationId,
                dedupeKey: `security-threat:${event.id}:${recipient}`,
                message: {
                  to: recipient,
                  from: DEFAULT_EMAIL_FROM,
                  subject: message.subject,
                  text: message.text,
                  html: message.html,
                },
              }),
            { concurrency: 2, discard: true },
          );
        }
      }

      yield* markSecurityEventNotified(input.db, event.id, now);
      detections += 1;
    }

    for (const agent of agents) {
      const device = deviceById.get(agent.deviceId);
      const settings =
        settingsByOrg.get(agent.organizationId) ?? defaultSecuritySettings(agent.organizationId);
      const organization = organizationById.get(agent.organizationId);
      const tenantName = organization?.displayName || organization?.name || "Mattrax";
      const posture = deriveSecurityPosture({
        agent: securityAgentInfoFor(agent),
        required: settings.requireEndpointProtection,
        now,
      });

      // Turning the requirement off stops alerts for stale or never-inventory
      // devices. Do not mark the episode notified: re-enabling the policy should
      // alert once for the state it finds.
      if (!settings.requireEndpointProtection) continue;

      if (posture.posture === "protected" || !device) {
        yield* markSecurityAgentNotified(input.db, agent.deviceId, now);
        continue;
      }

      yield* dispatchWebhookEvent(
        input.db,
        {
          organizationId: agent.organizationId,
          type: "security.agent_unhealthy",
          data: {
            deviceId: device.id,
            deviceName: device.name,
            product: agent.product,
            version: agent.version,
            installed: agent.installed,
            running: agent.running,
            posture: posture.posture,
            lastCheckInAt: iso(agent.lastCheckInAt),
            detail: posture.detail,
          },
        },
        { authSecret: input.authSecret, now },
      );

      const recipients = settings.notificationEmails ?? [];

      if (input.email && recipients.length > 0) {
        const message = securityAgentUnhealthyEmail({
          tenantName,
          deviceName: device.name,
          deviceId: device.id,
          product: agent.product,
          posture: posture.label,
          detail: posture.detail,
          lastCheckInAt: agent.lastCheckInAt,
          supportEmail: organization?.supportEmail ?? null,
        });

        yield* Effect.forEach(
          recipients,
          (recipient) =>
            sendTransactionalEmail({
              db: input.db,
              email: input.email!,
              template: "security_agent_unhealthy",
              recipient,
              organizationId: agent.organizationId,
              dedupeKey: `security-agent:${agent.deviceId}:${agent.updatedAt.getTime()}:${recipient}`,
              message: {
                to: recipient,
                from: DEFAULT_EMAIL_FROM,
                subject: message.subject,
                text: message.text,
                html: message.html,
              },
            }),
          { concurrency: 2, discard: true },
        );
      }

      yield* markSecurityAgentNotified(input.db, agent.deviceId, now);
      unhealthy += 1;
    }

    return { detections, unhealthy };
  });
