import { Schema } from "effect";
import { ENDPOINT_SIGNATURE_STATUSES } from "./endpointCatalogue.ts";

export const ENDPOINT_SECURITY_PROVIDER_KINDS = [
  "mattrax-agent",
  "jamf-protect",
  "microsoft-defender",
  "sentinelone",
  "generic-webhook",
] as const;

export type EndpointSecurityProviderKind = (typeof ENDPOINT_SECURITY_PROVIDER_KINDS)[number];

export const EndpointSecurityProviderKind = Schema.Literals(ENDPOINT_SECURITY_PROVIDER_KINDS);

export const ENDPOINT_SECURITY_PROVIDER_LABELS: Record<EndpointSecurityProviderKind, string> = {
  "mattrax-agent": "mattraxd agent",
  "jamf-protect": "Jamf Protect",
  "microsoft-defender": "Microsoft Defender",
  sentinelone: "SentinelOne",
  "generic-webhook": "Generic webhook",
};

/** Providers whose detections arrive through an HTTPS webhook we can accept. */
export const WEBHOOK_SECURITY_PROVIDER_KINDS: ReadonlySet<EndpointSecurityProviderKind> = new Set([
  "jamf-protect",
  "microsoft-defender",
  "sentinelone",
  "generic-webhook",
]);

export const SECURITY_PROVIDER_STATUSES = ["active", "warning", "disabled"] as const;

export const SecurityProviderStatus = Schema.Literals(SECURITY_PROVIDER_STATUSES);

export type SecurityProviderStatus = typeof SecurityProviderStatus.Type;

export const SECURITY_EVENT_SEVERITIES = [
  "critical",
  "high",
  "medium",
  "low",
  "info",
  "unknown",
] as const;

export const SecurityEventSeverity = Schema.Literals(SECURITY_EVENT_SEVERITIES);

export type SecurityEventSeverity = typeof SecurityEventSeverity.Type;

export const SECURITY_EVENT_ACTIONS = [
  "blocked",
  "quarantined",
  "remediated",
  "allowed",
  "detected",
  "unknown",
] as const;

export const SecurityEventAction = Schema.Literals(SECURITY_EVENT_ACTIONS);

export type SecurityEventAction = typeof SecurityEventAction.Type;

export const SECURITY_EVENT_ACTION_LABELS: Record<SecurityEventAction, string> = {
  blocked: "Blocked",
  quarantined: "Quarantined",
  remediated: "Remediated",
  allowed: "Allowed",
  detected: "Detected",
  unknown: "Unknown",
};

export const SECURITY_EVENT_SEVERITY_LABELS: Record<SecurityEventSeverity, string> = {
  critical: "Critical",
  high: "High",
  medium: "Medium",
  low: "Low",
  info: "Info",
  unknown: "Unknown",
};

export const SecuritySignatureStatus = Schema.Literals(ENDPOINT_SIGNATURE_STATUSES);

export type SecuritySignatureStatus = typeof SecuritySignatureStatus.Type;

/** One product in a collector report. Fields are optional so older agents work. */
export const SecurityAgentProduct = Schema.Struct({
  /** Catalogue id when the agent matched one; omitted for unknown products. */
  id: Schema.optional(Schema.String),
  name: Schema.String,
  bundleId: Schema.optional(Schema.String),
  executable: Schema.optional(Schema.String),
  version: Schema.optional(Schema.String),
  installed: Schema.Boolean,
  running: Schema.Boolean,
  /** Code-signing team id read from the bundle, when the platform can prove it. */
  teamId: Schema.optional(Schema.String),
});

export type SecurityAgentProduct = typeof SecurityAgentProduct.Type;

export const SECURITY_AGENT_SOURCES = ["mattrax-agent", "os", "provider"] as const;

export const SecurityAgentSource = Schema.Literals(SECURITY_AGENT_SOURCES);

export type SecurityAgentSource = typeof SecurityAgentSource.Type;

/**
 * Bounds enforced by the API, the provider webhook and the agent report
 * endpoint. The dashboard uses the same values so a client cannot present an
 * input the server will reject.
 */
export const SECURITY_LIMITS = {
  /** One report is a batch; a provider flush of a large detection set is split. */
  maxEventsPerReport: 100,
  /** Stored history per device before retention removes the oldest rows. */
  maxEventsPerDevice: 2_000,
  maxProductsPerReport: 20,
  maxTeamIdLength: 64,
  maxBundleIdLength: 255,
  maxExecutableLength: 255,
  maxThreatNameLength: 200,
  maxPathLength: 500,
  maxDetailLength: 1_000,
  maxProductLength: 120,
  maxProductVersionLength: 64,
  maxExternalIdLength: 191,
  maxNotificationEmails: 10,
  maxProvidersPerTenant: 10,
  defaultRetentionDays: 90,
  minRetentionDays: 7,
  maxRetentionDays: 365,
  /** A provider that has not reported in this window is shown as unhealthy. */
  providerWarningDays: 7,
  /** Agent reports older than this no longer count as installed/running. */
  agentStaleAfterDays: 7,
  /** A critical detection stays on the device health rollup for this long. */
  criticalDetectionWindowDays: 7,
  listLimitDefault: 50,
  listLimitMax: 200,
} as const;

/** How long a detection row is retained when the tenant has no setting. */
export const SECURITY_DEFAULT_RETENTION_DAYS = SECURITY_LIMITS.defaultRetentionDays;

/**
 * What a platform can actually prove. The dashboard renders this text next to
 * a device so a missing signal is never mistaken for a clean result.
 */
export type SecurityPlatformCapability = {
  readonly platform: "apple" | "win" | "android";
  /** `full` means an agent state and detections are available. */
  readonly mode: "agent" | "os-report" | "webhook-only" | "unavailable";
  readonly label: string;
  readonly detail: string;
};

export const securityPlatformCapability = (
  platform: "apple" | "win" | "android",
): SecurityPlatformCapability => {
  switch (platform) {
    case "apple":
      return {
        platform,
        mode: "agent",
        label: "Agent report",
        detail:
          "mattraxd reports the installed product, whether it is running and detections it receives. Jamf Protect, Defender and SentinelOne can also post detections to the tenant webhook.",
      };
    case "win":
      return {
        platform,
        mode: "os-report",
        label: "Reported by the device",
        detail:
          "Windows Defender state is shown only when a signed agent or provider report supplies it. OMA-DM inventory in this build does not expose Defender health, so Mattrax does not claim protection without a report.",
      };
    case "android":
      return {
        platform,
        mode: "unavailable",
        label: "Not provable",
        detail:
          "The Android Management API does not expose Play Protect state to Mattrax. The device shows as not reporting rather than as protected.",
      };
  }
};

export const SecurityReportEvent = Schema.Struct({
  /** Provider idempotency key. Preferred over the derived fingerprint. */
  externalId: Schema.optional(Schema.String),
  threatName: Schema.String,
  path: Schema.optional(Schema.String),
  action: SecurityEventAction,
  severity: SecurityEventSeverity,
  occurredAt: Schema.String,
  product: Schema.optional(Schema.String),
  productVersion: Schema.optional(Schema.String),
  detail: Schema.optional(Schema.String),
});

export type SecurityReportEvent = typeof SecurityReportEvent.Type;

export const SecurityAgentStatus = Schema.Struct({
  product: Schema.String,
  version: Schema.optional(Schema.String),
  installed: Schema.Boolean,
  running: Schema.Boolean,
  /** `os` for a Defender state read from the operating system. */
  source: Schema.optional(SecurityAgentSource),
  checkedInAt: Schema.optional(Schema.String),
  /** Signature verdict for the primary product, when a collector reported one. */
  signature: Schema.optional(SecuritySignatureStatus),
});

export type SecurityAgentStatus = typeof SecurityAgentStatus.Type;

/** The signed mattraxd report. Authentication is the device token. */
/**
 * The signed mattraxd report. `product`/`installed`/`running` stay the
 * platform-agnostic summary every agent must send; `products` carries the
 * per-product inventory a collector can prove. Providers that cannot enumerate
 * products keep sending only the summary.
 */
export const SecurityAgentReportRequest = Schema.Struct({
  product: Schema.String,
  version: Schema.optional(Schema.String),
  installed: Schema.Boolean,
  running: Schema.Boolean,
  checkedInAt: Schema.optional(Schema.String),
  signature: Schema.optional(SecuritySignatureStatus),
  products: Schema.optional(Schema.Array(SecurityAgentProduct)),
  events: Schema.optional(Schema.Array(SecurityReportEvent)),
});

export type SecurityAgentReportRequest = typeof SecurityAgentReportRequest.Type;

export const SecurityAgentReportResponse = Schema.Struct({
  accepted: Schema.Number,
  duplicates: Schema.Number,
  rejected: Schema.Number,
});

export type SecurityAgentReportResponse = typeof SecurityAgentReportResponse.Type;

/**
 * A provider webhook. At least one device identifier is required so a
 * detection can never be attached to an arbitrary device in the tenant.
 */
export const SecurityIngestRequest = Schema.Struct({
  deviceId: Schema.optional(Schema.String),
  serial: Schema.optional(Schema.String),
  /**
   * Optional summary. A detection-only webhook omits it and never rewrites the
   * device's collector evidence.
   */
  agent: Schema.optional(SecurityAgentStatus),
  /** Optional catalogue-matched inventory, when the provider can supply one. */
  products: Schema.optional(Schema.Array(SecurityAgentProduct)),
  events: Schema.Array(SecurityReportEvent),
});

export type SecurityIngestRequest = typeof SecurityIngestRequest.Type;

export const SecurityIngestResponse = Schema.Struct({
  accepted: Schema.Number,
  duplicates: Schema.Number,
  rejected: Schema.Number,
});

export type SecurityIngestResponse = typeof SecurityIngestResponse.Type;

const DAY_MS = 24 * 60 * 60 * 1000;

export const isCriticalSecuritySeverity = (severity: SecurityEventSeverity): boolean =>
  severity === "critical";

const SEVERITY_RANK: Record<SecurityEventSeverity, number> = {
  critical: 0,
  high: 1,
  medium: 2,
  low: 3,
  info: 4,
  unknown: 5,
};

export const compareSecuritySeverity = (
  left: SecurityEventSeverity,
  right: SecurityEventSeverity,
): number => SEVERITY_RANK[left] - SEVERITY_RANK[right];

const trim = (value: string | null | undefined): string => value?.trim() ?? "";

const utf8Length = (value: string): number => new TextEncoder().encode(value).length;

const parseTimestamp = (value: string | null | undefined): Date | null => {
  const text = trim(value);

  if (text === "") return null;
  const date = new Date(text);

  return Number.isNaN(date.getTime()) ? null : date;
};

/**
 * Stable 64-bit FNV-1a digest. Dedupe is a collision-resistant identity for a
 * provider event, not a security boundary; using a synchronous digest keeps
 * the validation helpers pure and usable in a browser.
 */
const digest = (value: string): string => {
  let hash = 0xcbf29ce484222325n;

  for (const byte of new TextEncoder().encode(value)) {
    hash ^= BigInt(byte);
    hash = BigInt.asUintN(64, hash * 0x100000001b3n);
  }

  return hash.toString(16).padStart(16, "0");
};

/**
 * Identity used by the unique index. Re-reporting the same detection is a
 * no-op. Device and provider are part of the key: a vendor's external id is
 * only unique within that vendor and device, and a shared detection must still
 * alert for each affected device.
 */
export const securityEventDedupeKey = (input: {
  readonly providerKind: EndpointSecurityProviderKind;
  readonly providerId?: string | null;
  readonly deviceId: string;
  readonly event: SecurityReportEvent;
}): string => {
  const externalId = trim(input.event.externalId);

  if (externalId !== "") {
    const key = `${input.providerKind}:${trim(input.providerId ?? "")}:${input.deviceId}:${externalId}`;

    // Truncating a key that includes a device id could make two devices share a
    // row; hash instead so the identity stays collision-resistant.
    return key.length <= SECURITY_LIMITS.maxExternalIdLength ? key : digest(key);
  }

  return digest(
    [
      input.providerKind,
      trim(input.providerId ?? ""),
      input.deviceId,
      trim(input.event.occurredAt),
      input.event.action,
      input.event.severity,
      trim(input.event.threatName),
      trim(input.event.path),
    ].join("\u0000"),
  );
};

/** Why a single detection must be rejected, or null when it is valid. */
export const securityReportEventProblem = (
  event: SecurityReportEvent,
  now: Date = new Date(),
): string | null => {
  const threatName = trim(event.threatName);

  if (threatName === "") return "threatName is required";
  if (utf8Length(threatName) > SECURITY_LIMITS.maxThreatNameLength)
    return `threatName is longer than ${SECURITY_LIMITS.maxThreatNameLength} bytes`;
  if (utf8Length(trim(event.path)) > SECURITY_LIMITS.maxPathLength)
    return `path is longer than ${SECURITY_LIMITS.maxPathLength} bytes`;
  if (utf8Length(trim(event.detail)) > SECURITY_LIMITS.maxDetailLength)
    return `detail is longer than ${SECURITY_LIMITS.maxDetailLength} bytes`;
  if (utf8Length(trim(event.product)) > SECURITY_LIMITS.maxProductLength)
    return "product is too long";
  if (utf8Length(trim(event.productVersion)) > SECURITY_LIMITS.maxProductVersionLength)
    return "productVersion is too long";
  if (utf8Length(trim(event.externalId)) > SECURITY_LIMITS.maxExternalIdLength)
    return "externalId is too long";
  const occurredAt = parseTimestamp(event.occurredAt);

  if (!occurredAt) return "occurredAt must be an ISO timestamp";
  // A clock a little ahead is harmless; a timestamp far in the future would
  // pin the row above the alert sweep forever.
  if (occurredAt.getTime() > now.getTime() + DAY_MS) return "occurredAt must not be in the future";

  return null;
};

/** Why an agent status must be rejected, or null when it is valid. */
export const securityAgentStatusProblem = (
  status: SecurityAgentStatus,
  now: Date = new Date(),
): string | null => {
  const product = trim(status.product);

  if (product === "") return "product is required";
  if (utf8Length(product) > SECURITY_LIMITS.maxProductLength) return "product is too long";
  if (utf8Length(trim(status.version)) > SECURITY_LIMITS.maxProductVersionLength)
    return "version is too long";
  if (!status.installed && status.running) return "running cannot be true when installed is false";
  const checkedInAt = status.checkedInAt === undefined ? null : parseTimestamp(status.checkedInAt);

  if (status.checkedInAt !== undefined && !checkedInAt)
    return "checkedInAt must be an ISO timestamp";

  if (checkedInAt && checkedInAt.getTime() > now.getTime() + DAY_MS)
    return "checkedInAt must not be in the future";

  return null;
};

/** Why a product inventory must be rejected, or null when it is valid. */
export const securityAgentProductsProblem = (
  products: ReadonlyArray<SecurityAgentProduct>,
): string | null => {
  if (products.length > SECURITY_LIMITS.maxProductsPerReport)
    return `A report may contain at most ${SECURITY_LIMITS.maxProductsPerReport} products`;

  for (const product of products) {
    if (trim(product.name) === "") return "product name is required";
    if (utf8Length(trim(product.name)) > SECURITY_LIMITS.maxProductLength)
      return "product name is too long";
    if (utf8Length(trim(product.version)) > SECURITY_LIMITS.maxProductVersionLength)
      return "product version is too long";
    if (utf8Length(trim(product.teamId)) > SECURITY_LIMITS.maxTeamIdLength)
      return "teamId is too long";
    if (utf8Length(trim(product.bundleId)) > SECURITY_LIMITS.maxBundleIdLength)
      return "bundleId is too long";
    if (utf8Length(trim(product.executable)) > SECURITY_LIMITS.maxExecutableLength)
      return "executable is too long";
    if (!product.installed && product.running)
      return "running cannot be true when installed is false";
  }

  return null;
};

export const securityReportProblem = (
  report: { readonly events?: ReadonlyArray<SecurityReportEvent> },
  now: Date = new Date(),
): string | null => {
  const events = report.events ?? [];

  if (events.length > SECURITY_LIMITS.maxEventsPerReport)
    return `A report may contain at most ${SECURITY_LIMITS.maxEventsPerReport} events`;

  for (const event of events) {
    const problem = securityReportEventProblem(event, now);

    if (problem) return problem;
  }

  return null;
};

/** One product row as the device security panel renders it. */
export const SecurityAgentProductInfo = Schema.Struct({
  catalogueId: Schema.optional(Schema.NullOr(Schema.String)),
  known: Schema.Boolean,
  name: Schema.String,
  vendor: Schema.optional(Schema.NullOr(Schema.String)),
  version: Schema.optional(Schema.NullOr(Schema.String)),
  bundleId: Schema.optional(Schema.NullOr(Schema.String)),
  executable: Schema.optional(Schema.NullOr(Schema.String)),
  installed: Schema.Boolean,
  running: Schema.Boolean,
  teamId: Schema.optional(Schema.NullOr(Schema.String)),
  signature: SecuritySignatureStatus,
});

export type SecurityAgentProductInfo = typeof SecurityAgentProductInfo.Type;

export const SecurityAgentInfo = Schema.Struct({
  product: Schema.NullOr(Schema.String),
  version: Schema.NullOr(Schema.String),
  installed: Schema.Boolean,
  running: Schema.Boolean,
  source: SecurityAgentSource,
  /** False when the running product is not in the catalogue. */
  known: Schema.optional(Schema.Boolean),
  /** Signature verdict for the primary product. */
  signature: Schema.optional(SecuritySignatureStatus),
  lastCheckInAt: Schema.NullOr(Schema.String),
  /** The most recent detection severity known for this device. */
  lastDetectionAt: Schema.NullOr(Schema.String),
  lastDetectionSeverity: Schema.NullOr(SecurityEventSeverity),
});

export type SecurityAgentInfo = typeof SecurityAgentInfo.Type;

/** Freshness is measured against the report clock, not the row's write time. */
export const securityAgentIsStale = (
  lastCheckInAt: string | null | undefined,
  now: Date = new Date(),
): boolean => {
  const checkedInAt = parseTimestamp(lastCheckInAt ?? null);

  if (!checkedInAt) return true;

  return now.getTime() - checkedInAt.getTime() > SECURITY_LIMITS.agentStaleAfterDays * DAY_MS;
};

/**
 * A device is protected only with fresh, installed, running *and verified*
 * evidence. An uncatalogued product, a signature mismatch and a vendor whose
 * team id is not catalogued are all "unverified", never "protected".
 */
export const securityAgentIsProtecting = (
  agent:
    | Pick<SecurityAgentInfo, "installed" | "running" | "lastCheckInAt" | "known" | "signature">
    | null
    | undefined,
  now: Date = new Date(),
): boolean =>
  agent != null &&
  agent.installed &&
  agent.running &&
  agent.known !== false &&
  agent.signature === "verified" &&
  !securityAgentIsStale(agent.lastCheckInAt, now);

export const SECURITY_POSTURES = [
  "protected",
  "not_reporting",
  "stopped",
  "missing",
  "unverified",
  "threat",
] as const;

export const SecurityPosture = Schema.Literals(SECURITY_POSTURES);

export type SecurityPosture = typeof SecurityPosture.Type;

export const SECURITY_POSTURE_LABELS: Record<SecurityPosture, string> = {
  protected: "Protected",
  not_reporting: "Not reporting",
  stopped: "Agent stopped",
  missing: "Agent missing",
  unverified: "Unverified",
  threat: "Threat detected",
};

export type SecurityPostureSummary = {
  readonly posture: SecurityPosture;
  readonly label: string;
  readonly detail: string;
  readonly stale: boolean;
  readonly criticalRecently: boolean;
};

/**
 * Device posture from the latest report and the recent history. A critical
 * detection outranks everything else so an infected device never reads as
 * merely "not reporting".
 */
export const deriveSecurityPosture = (input: {
  readonly agent: SecurityAgentInfo | null;
  readonly required: boolean;
  readonly now?: Date;
}): SecurityPostureSummary => {
  const now = input.now ?? new Date();
  const agent = input.agent;
  const lastDetection = parseTimestamp(agent?.lastDetectionAt ?? null);
  const criticalRecently =
    agent?.lastDetectionSeverity === "critical" &&
    lastDetection !== null &&
    now.getTime() - lastDetection.getTime() <= SECURITY_LIMITS.criticalDetectionWindowDays * DAY_MS;

  if (criticalRecently)
    return {
      posture: "threat",
      label: SECURITY_POSTURE_LABELS.threat,
      detail: "A critical malware detection was reported in the last week.",
      stale: false,
      criticalRecently: true,
    };

  if (!agent || securityAgentIsStale(agent.lastCheckInAt, now))
    return {
      posture: "not_reporting",
      label: SECURITY_POSTURE_LABELS.not_reporting,
      detail: input.required
        ? "Endpoint protection is required but this device has not reported its agent."
        : "No endpoint-protection report has been received from this device.",
      stale: true,
      criticalRecently: false,
    };

  if (!agent.installed)
    return {
      posture: "missing",
      label: SECURITY_POSTURE_LABELS.missing,
      detail: "The device reports no endpoint-protection agent installed.",
      stale: false,
      criticalRecently: false,
    };

  if (!agent.running)
    return {
      posture: "stopped",
      label: SECURITY_POSTURE_LABELS.stopped,
      detail: "The agent is installed but its last report says it is not running.",
      stale: false,
      criticalRecently: false,
    };

  if (agent.known === false)
    return {
      posture: "unverified",
      label: SECURITY_POSTURE_LABELS.unverified,
      detail:
        "An endpoint-protection process is running, but it is not in Mattrax's catalogue, so it cannot be counted as protection.",
      stale: false,
      criticalRecently: false,
    };

  if (agent.signature !== "verified")
    return {
      posture: "unverified",
      label: SECURITY_POSTURE_LABELS.unverified,
      detail:
        agent.signature === "mismatch"
          ? "The product is running, but its code signature does not match the vendor's expected signing identity."
          : "The product is running, but its code signature is not verified against a catalogued vendor identity.",
      stale: false,
      criticalRecently: false,
    };

  return {
    posture: "protected",
    label: SECURITY_POSTURE_LABELS.protected,
    detail:
      agent.source === "provider" || agent.source === "os"
        ? "The reported product is catalogued with a verified vendor signature."
        : "The agent reports a catalogued product that is installed, running and signed by the vendor.",
    stale: false,
    criticalRecently: false,
  };
};

/** One detection as the dashboard renders it. */
export const SecurityEventInfo = Schema.Struct({
  id: Schema.String,
  deviceId: Schema.String,
  deviceName: Schema.String,
  providerId: Schema.optional(Schema.NullOr(Schema.String)),
  providerKind: EndpointSecurityProviderKind,
  threatName: Schema.String,
  path: Schema.optional(Schema.NullOr(Schema.String)),
  action: SecurityEventAction,
  severity: SecurityEventSeverity,
  occurredAt: Schema.String,
  receivedAt: Schema.String,
  product: Schema.optional(Schema.NullOr(Schema.String)),
  productVersion: Schema.optional(Schema.NullOr(Schema.String)),
  detail: Schema.optional(Schema.NullOr(Schema.String)),
  occurrenceCount: Schema.Number,
});

export type SecurityEventInfo = typeof SecurityEventInfo.Type;

export const SecurityEventListResponse = Schema.Struct({
  events: Schema.Array(SecurityEventInfo),
  truncated: Schema.Boolean,
});

export type SecurityEventListResponse = typeof SecurityEventListResponse.Type;

export const SecuritySettings = Schema.Struct({
  requireEndpointProtection: Schema.Boolean,
  retentionDays: Schema.Number,
  notificationEmails: Schema.Array(Schema.String),
  updatedAt: Schema.optional(Schema.NullOr(Schema.String)),
});

export type SecuritySettings = typeof SecuritySettings.Type;

export const PatchSecuritySettingsRequest = Schema.Struct({
  requireEndpointProtection: Schema.optional(Schema.Boolean),
  retentionDays: Schema.optional(Schema.Number),
  notificationEmails: Schema.optional(Schema.Array(Schema.String)),
});

export type PatchSecuritySettingsRequest = typeof PatchSecuritySettingsRequest.Type;

export const SecurityProviderInfo = Schema.Struct({
  id: Schema.String,
  kind: EndpointSecurityProviderKind,
  name: Schema.String,
  status: SecurityProviderStatus,
  /** Non-secret material is configured, for example an API token. */
  credentialConfigured: Schema.Boolean,
  credentialSuffix: Schema.optional(Schema.NullOr(Schema.String)),
  /** Only webhook kinds have an ingest URL and a token suffix. */
  webhookConfigured: Schema.Boolean,
  pollConfigured: Schema.Boolean,
  lastReportAt: Schema.optional(Schema.NullOr(Schema.String)),
  lastError: Schema.optional(Schema.NullOr(Schema.String)),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type SecurityProviderInfo = typeof SecurityProviderInfo.Type;

export const CreateSecurityProviderRequest = Schema.Struct({
  kind: EndpointSecurityProviderKind,
  name: Schema.String,
  credential: Schema.optional(Schema.String),
  pollUrl: Schema.optional(Schema.String),
});

export type CreateSecurityProviderRequest = typeof CreateSecurityProviderRequest.Type;

export const CreateSecurityProviderResponse = Schema.Struct({
  id: Schema.String,
  /** Returned once. Only a suffix is visible afterwards. */
  ingestToken: Schema.optional(Schema.String),
});

export type CreateSecurityProviderResponse = typeof CreateSecurityProviderResponse.Type;

export const PatchSecurityProviderRequest = Schema.Struct({
  name: Schema.optional(Schema.String),
  credential: Schema.optional(Schema.NullOr(Schema.String)),
  pollUrl: Schema.optional(Schema.NullOr(Schema.String)),
  enabled: Schema.optional(Schema.Boolean),
});

export type PatchSecurityProviderRequest = typeof PatchSecurityProviderRequest.Type;

export const SecurityFleetCounts = Schema.Struct({
  total: Schema.Number,
  protected: Schema.Number,
  unprotected: Schema.Number,
  notReporting: Schema.Number,
  stopped: Schema.Number,
  missing: Schema.Number,
  unverified: Schema.Number,
  threat: Schema.Number,
  criticalDetections: Schema.Number,
});

export type SecurityFleetCounts = typeof SecurityFleetCounts.Type;

export const UnprotectedDeviceInfo = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  platform: Schema.String,
  posture: SecurityPosture,
  lastCheckInAt: Schema.optional(Schema.NullOr(Schema.String)),
});

export type UnprotectedDeviceInfo = typeof UnprotectedDeviceInfo.Type;

export const SecurityOverviewResponse = Schema.Struct({
  settings: SecuritySettings,
  providers: Schema.Array(SecurityProviderInfo),
  counts: SecurityFleetCounts,
  unprotectedDevices: Schema.Array(UnprotectedDeviceInfo),
  recentEvents: Schema.Array(SecurityEventInfo),
});

export type SecurityOverviewResponse = typeof SecurityOverviewResponse.Type;

export const DeviceSecurityResponse = Schema.Struct({
  deviceId: Schema.String,
  deviceName: Schema.String,
  platform: Schema.String,
  capability: Schema.String,
  capabilityDetail: Schema.String,
  required: Schema.Boolean,
  posture: SecurityPosture,
  postureDetail: Schema.String,
  agent: Schema.optional(Schema.NullOr(SecurityAgentInfo)),
  /** Every product the device last reported, matched server-side. */
  products: Schema.optional(Schema.Array(SecurityAgentProductInfo)),
  events: Schema.Array(SecurityEventInfo),
});

export type DeviceSecurityResponse = typeof DeviceSecurityResponse.Type;

/**
 * Validate the tenant-level settings. The server caps retention rather than
 * silently changing a submitted value, so an operator sees what was stored.
 */
export const securitySettingsProblem = (input: PatchSecuritySettingsRequest): string | null => {
  if (
    input.retentionDays !== undefined &&
    (!Number.isInteger(input.retentionDays) ||
      input.retentionDays < SECURITY_LIMITS.minRetentionDays ||
      input.retentionDays > SECURITY_LIMITS.maxRetentionDays)
  )
    return `retentionDays must be an integer between ${SECURITY_LIMITS.minRetentionDays} and ${SECURITY_LIMITS.maxRetentionDays}`;

  if (
    input.notificationEmails !== undefined &&
    input.notificationEmails.length > SECURITY_LIMITS.maxNotificationEmails
  )
    return `At most ${SECURITY_LIMITS.maxNotificationEmails} notification recipients are allowed`;

  for (const email of input.notificationEmails ?? []) {
    const value = email.trim();

    if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value))
      return `${value || "An empty value"} is not an email`;
  }

  return null;
};

/** Normalise recipients once so duplicate addresses cannot double-send. */
export const normalizeNotificationEmails = (
  emails: ReadonlyArray<string>,
): ReadonlyArray<string> => [
  ...new Set(
    emails.flatMap((email) => {
      const value = email.trim().toLowerCase();

      return value.length > 0 ? [value] : [];
    }),
  ),
];

/** Only `https` polling targets are accepted, matching the webhook policy. */
export const securityPollUrlProblem = (value: string | null | undefined): string | null => {
  const text = trim(value);

  if (text === "") return null;

  try {
    const url = new URL(text);

    if (url.protocol !== "https:") return "The polling URL must use https";
    if (url.username || url.password) return "The polling URL must not embed credentials";

    return null;
  } catch {
    return "The polling URL is not a valid URL";
  }
};

/** A provider that has not reported within the warning window. */
export const securityProviderIsStale = (
  lastReportAt: Date | string | null | undefined,
  now: Date = new Date(),
): boolean => {
  const at = parseTimestamp(
    lastReportAt instanceof Date ? lastReportAt.toISOString() : (lastReportAt ?? null),
  );

  if (!at) return true;

  return now.getTime() - at.getTime() > SECURITY_LIMITS.providerWarningDays * DAY_MS;
};
