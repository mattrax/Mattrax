/**
 * Application usage and software licence compliance.
 *
 * Installed applications are an MDM inventory snapshot; usage is foreground
 * time sampled by an endpoint agent and reported once per day. This module owns
 * the wire contract, the ingestion normaliser and the pure comparison between
 * installed/used applications and a licensed title.
 *
 * Honesty rules:
 *
 * - Only macOS has a usage sampler today. Windows inventory reports installed
 *   applications but not foreground time; Android and iOS report neither. The
 *   capability table says so and the report never treats "no usage rows" as
 *   "unused" unless the platform actually reports usage.
 * - A licence metric of per-user or per-seat is compared with installed
 *   devices, because Mattrax has no entitled-user link. The report marks that
 *   basis instead of implying it counted named users.
 * - Usage is aggregate seconds per application per device per UTC day. No
 *   window titles, document names or URLs are accepted by the endpoint.
 */

import { Schema } from "effect";

const DAY_MS = 24 * 60 * 60 * 1_000;

export const APPLICATION_USAGE_DAYS = 90;
export const APPLICATION_USAGE_DEFAULT_RETENTION_DAYS = 365;
export const APPLICATION_USAGE_MIN_RETENTION_DAYS = 30;
export const APPLICATION_USAGE_MAX_RETENTION_DAYS = 730;
export const APPLICATION_USAGE_MAX_APPS_PER_REPORT = 500;
/** Bound for a licence's annual cost, in minor units (100 million). */
export const SOFTWARE_COMPLIANCE_MAX_ANNUAL_COST_CENTS = 10_000_000_000;
/** Bound on the tenant-wide compliance report's application rows. */
export const SOFTWARE_COMPLIANCE_MAX_APPLICATIONS = 2_000;
export const APPLICATION_USAGE_MAX_SECONDS_PER_APP = 86_400;
/** The application name column is a varchar(255); truncate rather than reject. */
export const APPLICATION_USAGE_MAX_NAME_LENGTH = 255;

export const ApplicationUsagePlatform = Schema.Literals(["macos", "windows", "android"]);
export type ApplicationUsagePlatform = typeof ApplicationUsagePlatform.Type;

/**
 * Where each platform stands, so the UI never presents an unsupported platform
 * as "no usage recorded".
 */
export type ApplicationUsageCapability = {
  readonly platform: ApplicationUsagePlatform;
  readonly label: string;
  readonly reportsUsage: boolean;
  readonly reason: string;
};

export const APPLICATION_USAGE_CAPABILITIES: ReadonlyArray<ApplicationUsageCapability> = [
  {
    platform: "macos",
    label: "macOS",
    reportsUsage: true,
    reason:
      "The mattraxd agent samples the frontmost application every 15 seconds and reports active seconds per bundle id per day. It pauses while the screen is asleep or the user is idle, and never sends window titles or document names. Usage stays unknown until a device with agent credentials actually reports.",
  },
  {
    platform: "windows",
    label: "Windows",
    reportsUsage: false,
    reason:
      "Windows inventory reports installed applications, not foreground time, and no Windows usage sampler ships in this release. Application usage stays unknown for Windows instead of being shown as zero.",
  },
  {
    platform: "android",
    label: "Android",
    reportsUsage: false,
    reason:
      "The Android Management API reports install and state information, not foreground usage. Mattrax does not ask for Android usage access.",
  },
];

/** Apple inventory reports an edition, not the platform; carry the family. */
export type AppleApplicationFamily = "macos" | "ios" | "ipados" | "other";

export const appleApplicationFamily = (
  osEdition: string | null | undefined,
): AppleApplicationFamily => {
  const edition = osEdition?.trim().toLowerCase() ?? "";

  if (/mac|os x/.test(edition)) return "macos";
  if (/ipad/.test(edition)) return "ipados";
  if (/ios|iphone|ipod/.test(edition)) return "ios";

  return "other";
};

/** Usage support for one installed application, including its Apple family. */
export const installedApplicationUsageCapability = (app: {
  readonly platform: LicensedSoftwarePlatform | null;
  readonly appleFamily: AppleApplicationFamily | null;
}): ApplicationUsageCapability | null => {
  if (!app.platform) return null;

  if (app.platform === "apple")
    return app.appleFamily === "macos" ? applicationUsageCapability("apple") : null;

  return applicationUsageCapability(app.platform);
};

export const applicationUsageCapability = (
  platform: string | null | undefined,
): ApplicationUsageCapability | null => {
  if (platform === "apple") return APPLICATION_USAGE_CAPABILITIES[0]!;
  if (platform === "win") return APPLICATION_USAGE_CAPABILITIES[1]!;
  if (platform === "android") return APPLICATION_USAGE_CAPABILITIES[2]!;

  return null;
};

/** One application's aggregate for one UTC day, as reported by an agent. */
export const ApplicationUsageAgentEntry = Schema.Struct({
  /** Apple bundle id, Windows ProductCode or Android package name. */
  applicationId: Schema.String,
  name: Schema.optional(Schema.NullOr(Schema.String)),
  /** Foreground seconds for this application on this device and day. */
  activeSeconds: Schema.Finite,
});

export type ApplicationUsageAgentEntry = typeof ApplicationUsageAgentEntry.Type;

export const ApplicationUsageReportRequest = Schema.Struct({
  /** UTC calendar day, `YYYY-MM-DD`. A retry replaces the same rows. */
  day: Schema.String,
  apps: Schema.Array(ApplicationUsageAgentEntry),
});

export type ApplicationUsageReportRequest = typeof ApplicationUsageReportRequest.Type;

export const ApplicationUsageReportResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  day: Schema.String,
  stored: Schema.Finite,
  /** True when the tenant opted out; the report was accepted but discarded. */
  disabled: Schema.Boolean,
});

export type ApplicationUsageReportResponse = typeof ApplicationUsageReportResponse.Type;

export type ApplicationUsageUpsertRow = {
  readonly applicationId: string;
  readonly name: string | null;
  readonly activeSeconds: number;
};

export type NormalisedApplicationUsageReport = {
  readonly day: string;
  readonly rows: ReadonlyArray<ApplicationUsageUpsertRow>;
};

/** Accept a real UTC day, not an arbitrary date string MySQL may coerce. */
export const applicationUsageDay = (
  value: string,
  now: Date = new Date(),
): { readonly day: string } | { readonly problem: string } => {
  const day = value.trim();

  if (!/^\d{4}-\d{2}-\d{2}$/.test(day))
    return { problem: "Report the day as YYYY-MM-DD in UTC." };

  const parsed = new Date(`${day}T00:00:00.000Z`);

  if (!Number.isFinite(parsed.getTime()) || parsed.toISOString().slice(0, 10) !== day)
    return { problem: "That is not a real calendar day." };

  const today = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate()));
  const earliest = new Date(today.getTime() - 7 * DAY_MS);
  const latest = new Date(today.getTime() + DAY_MS);

  if (parsed < earliest || parsed > latest)
    return { problem: "Usage can be reported for the last seven days, and at most one day ahead." };

  return { day };
};

/**
 * Validate and fold an agent report. Duplicate ids are summed and capped at a
 * day, so a retry or two sessions for the same app cannot inflate usage beyond
 * the time that exists in a day.
 */
export const normaliseApplicationUsageReport = (
  payload: ApplicationUsageReportRequest,
  now: Date = new Date(),
): { readonly report: NormalisedApplicationUsageReport } | { readonly problem: string } => {
  const day = applicationUsageDay(payload.day, now);

  if ("problem" in day) return day;

  if (payload.apps.length > APPLICATION_USAGE_MAX_APPS_PER_REPORT)
    return { problem: `Report at most ${APPLICATION_USAGE_MAX_APPS_PER_REPORT} applications per day.` };

  const rows = new Map<string, ApplicationUsageUpsertRow>();

  for (const entry of payload.apps) {
    // Bundle ids, MSI ProductCodes and Android packages are case-insensitive.
    // Normalising here means a retry or a differently-cased report cannot
    // create a second row that the case-insensitive MySQL key would reject.
    const applicationId = entry.applicationId.trim().toLowerCase();

    if (!applicationId) return { problem: "An application id is required." };

    if (applicationId.length > 255)
      return { problem: "An application id is longer than 255 characters." };

    if (!Number.isFinite(entry.activeSeconds) || entry.activeSeconds < 0)
      return { problem: `${applicationId} reported an invalid active-seconds value.` };

    const name = entry.name?.trim().slice(0, APPLICATION_USAGE_MAX_NAME_LENGTH) || null;
    const existing = rows.get(applicationId);

    rows.set(applicationId, {
      applicationId,
      name: existing?.name ?? name,
      activeSeconds: Math.min(
        (existing?.activeSeconds ?? 0) + Math.trunc(entry.activeSeconds),
        APPLICATION_USAGE_MAX_SECONDS_PER_APP,
      ),
    });
  }

  return { report: { day: day.day, rows: [...rows.values()] } };
};

/** Retention cutoff for a tenant's setting. Zero keeps rows indefinitely. */
export const applicationUsageRetentionCutoff = (
  now: Date,
  retentionDays: number,
): string | null => {
  if (!Number.isFinite(retentionDays) || retentionDays <= 0) return null;

  const days = Math.min(
    Math.max(Math.trunc(retentionDays), APPLICATION_USAGE_MIN_RETENTION_DAYS),
    APPLICATION_USAGE_MAX_RETENTION_DAYS,
  );

  return new Date(now.getTime() - days * DAY_MS).toISOString().slice(0, 10);
};

export const LicensedSoftwarePlatform = Schema.Literals(["apple", "win", "android"]);

export type LicensedSoftwarePlatform = typeof LicensedSoftwarePlatform.Type;

export const LICENCE_METRICS = ["per-device", "per-user", "per-seat"] as const;

export const LicenceMetric = Schema.Literals(LICENCE_METRICS);

export type LicenceMetric = typeof LicenceMetric.Type;

export const LicensedSoftwareInput = Schema.Struct({
  name: Schema.String,
  vendor: Schema.optional(Schema.NullOr(Schema.String)),
  platform: LicensedSoftwarePlatform,
  /** Bundle id, MSI ProductCode or Android package. Null matches by name. */
  identifier: Schema.optional(Schema.NullOr(Schema.String)),
  licenseMetric: LicenceMetric,
  seatsOwned: Schema.Finite,
  renewalAt: Schema.optional(Schema.NullOr(Schema.String)),
  annualCostCents: Schema.optional(Schema.NullOr(Schema.Finite)),
  currency: Schema.optional(Schema.NullOr(Schema.String)),
  notes: Schema.optional(Schema.NullOr(Schema.String)),
});

export type LicensedSoftwareInput = typeof LicensedSoftwareInput.Type;

export const LicensedSoftwareNode = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  vendor: Schema.NullOr(Schema.String),
  platform: LicensedSoftwarePlatform,
  identifier: Schema.NullOr(Schema.String),
  licenseMetric: LicenceMetric,
  seatsOwned: Schema.Finite,
  renewalAt: Schema.NullOr(Schema.String),
  annualCostCents: Schema.NullOr(Schema.Finite),
  currency: Schema.NullOr(Schema.String),
  notes: Schema.NullOr(Schema.String),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type LicensedSoftwareNode = typeof LicensedSoftwareNode.Type;

/** A persisted licence row, before presentation. */
export type LicensedSoftwareRow = {
  readonly id: string;
  readonly name: string;
  readonly vendor: string | null;
  readonly platform: string;
  readonly identifier: string | null;
  readonly licenseMetric: string;
  readonly seatsOwned: number;
  readonly renewalAt: Date | null;
  readonly annualCostCents: number | null;
  readonly currency: string | null;
  readonly notes: string | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

export const licensedSoftwareNodeFromRow = (row: LicensedSoftwareRow): LicensedSoftwareNode => ({
  id: row.id,
  name: row.name,
  vendor: row.vendor,
  platform: row.platform === "win" ? "win" : row.platform === "android" ? "android" : "apple",
  identifier: row.identifier,
  licenseMetric:
    row.licenseMetric === "per-user" || row.licenseMetric === "per-seat"
      ? row.licenseMetric
      : "per-device",
  seatsOwned: Math.max(0, Math.trunc(row.seatsOwned)),
  renewalAt: row.renewalAt?.toISOString() ?? null,
  annualCostCents: row.annualCostCents,
  currency: row.currency,
  notes: row.notes,
  createdAt: row.createdAt.toISOString(),
  updatedAt: row.updatedAt.toISOString(),
});

/** Cross-field validation for a licence record. */
export const licensedSoftwareProblem = (input: LicensedSoftwareInput): string | undefined => {
  if (!input.name.trim()) return "A licence needs a title name.";

  if (input.name.trim().length > 255) return "The licence name is too long.";

  if (input.identifier && input.identifier.trim().length > 255)
    return "The identifier is too long.";

  if (!Number.isFinite(input.seatsOwned) || input.seatsOwned < 0)
    return "Seats owned must be zero or more.";

  if (input.seatsOwned > 10_000_000) return "That seat count is not plausible.";

  if (input.annualCostCents !== undefined && input.annualCostCents !== null) {
    if (!Number.isFinite(input.annualCostCents) || input.annualCostCents < 0)
      return "Annual cost must be zero or more.";

    if (input.annualCostCents > SOFTWARE_COMPLIANCE_MAX_ANNUAL_COST_CENTS)
      return "Annual cost is above the supported maximum.";
  }

  const currency = input.currency?.trim() ?? "";

  if (currency && !/^[A-Za-z]{3}$/.test(currency))
    return "Use a three-letter currency code, for example USD.";

  if (input.renewalAt) {
    const renewal = new Date(input.renewalAt);

    if (!Number.isFinite(renewal.getTime())) return "The renewal date is invalid.";
  }

  return undefined;
};

/** Normalise a validated input for persistence. */
export const licensedSoftwareInput = (input: LicensedSoftwareInput) => ({
  name: input.name.trim(),
  vendor: input.vendor?.trim() || null,
  platform: input.platform,
  identifier: input.identifier?.trim() || null,
  licenseMetric: input.licenseMetric,
  seatsOwned: Math.max(0, Math.trunc(input.seatsOwned)),
  renewalAt: input.renewalAt ? new Date(input.renewalAt) : null,
  annualCostCents:
    input.annualCostCents === undefined || input.annualCostCents === null
      ? null
      : Math.trunc(input.annualCostCents),
  currency: input.currency?.trim().toUpperCase() || null,
  notes: input.notes?.trim() || null,
});

export const LICENCE_COMPLIANCE_STATUSES = [
  "compliant",
  "over-allocated",
  "unused",
  "unknown",
] as const;

export const LicenceComplianceStatus = Schema.Literals(LICENCE_COMPLIANCE_STATUSES);

export type LicenceComplianceStatus = typeof LicenceComplianceStatus.Type;

/** One installed-application aggregate for the tenant. */
export type InstalledApplicationSummary = {
  readonly applicationId: string;
  readonly name: string | null;
  readonly platform: LicensedSoftwarePlatform;
  /** Apple family when the platform is apple; null otherwise. */
  readonly appleFamily: AppleApplicationFamily | null;
  readonly deviceCount: number;
  readonly lastReportedAt: Date | null;
};

/** One usage aggregate for the tenant, over the window the query selected. */
export type ApplicationUsageSummary = {
  readonly applicationId: string;
  readonly name: string | null;
  readonly platform: LicensedSoftwarePlatform | null;
  readonly deviceCount: number;
  readonly lastDay: string | null;
  /** Foreground seconds in the same window; absent in older callers. */
  readonly activeSeconds?: number;
};

export type LicensedSoftwareRecord = LicensedSoftwareNode & {
  readonly createdAtDate: Date;
  readonly updatedAtDate: Date;
};

export type ApplicationComplianceRow = {
  readonly applicationId: string;
  readonly name: string | null;
  readonly platform: LicensedSoftwarePlatform | null;
  readonly installedDevices: number;
  readonly usedLast30Days: number;
  readonly usedLast90Days: number;
  /** Aggregate foreground seconds in the last 30 days. */
  readonly activeSeconds: number;
  readonly lastUsedAt: string | null;
  readonly lastReportedAt: string | null;
  /** Usage is only meaningful on a platform that reports it. */
  readonly usageReported: boolean;
  readonly licence: {
    readonly id: string;
    readonly name: string;
    readonly seatsOwned: number;
    readonly status: LicenceComplianceStatus;
    readonly renewalDue: boolean;
  } | null;
};

export type LicenceComplianceRow = {
  readonly id: string;
  readonly name: string;
  readonly vendor: string | null;
  readonly platform: LicensedSoftwarePlatform;
  readonly identifier: string | null;
  readonly licenseMetric: LicenceMetric;
  readonly seatsOwned: number;
  readonly installedDevices: number;
  readonly usedLast30Days: number;
  readonly usedLast90Days: number;
  readonly seatsAvailable: number;
  readonly overBy: number;
  readonly status: LicenceComplianceStatus;
  /** True only when this tenant reports usage and every match can report it. */
  readonly usageReported: boolean;
  readonly renewalAt: string | null;
  readonly renewalDue: boolean;
  readonly annualCostCents: number | null;
  readonly currency: string | null;
  readonly lastUsedAt: string | null;
  /**
   * `device` for every metric today. Per-user and per-seat titles are compared
   * with devices because Mattrax has no entitled-user link.
   */
  readonly countBasis: "device";
  readonly notes: string | null;
  readonly updatedAt: string;
};

export type SoftwareComplianceReport = typeof SoftwareComplianceReportSchema.Type & {
  readonly applicationsTruncated: boolean;
  readonly generatedAt: string;
  readonly usage: {
    readonly enabled: boolean;
    readonly retentionDays: number;
    readonly devicesReporting: number;
    readonly applicationsTracked: number;
    readonly lastReportedDay: string | null;
  };
  readonly capabilities: ReadonlyArray<ApplicationUsageCapability>;
  readonly totals: {
    readonly licences: number;
    readonly overAllocated: number;
    readonly unused: number;
    readonly seatsOwned: number;
    readonly installedDevices: number;
    readonly renewalsDue: number;
  };
  readonly licences: ReadonlyArray<LicenceComplianceRow>;
  readonly applications: ReadonlyArray<ApplicationComplianceRow>;
};

/** Wire schema for the report. Kept next to the builder so the two cannot drift. */
export const LicenceComplianceRowSchema = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  vendor: Schema.NullOr(Schema.String),
  platform: LicensedSoftwarePlatform,
  identifier: Schema.NullOr(Schema.String),
  licenseMetric: LicenceMetric,
  seatsOwned: Schema.Finite,
  installedDevices: Schema.Finite,
  usedLast30Days: Schema.Finite,
  usedLast90Days: Schema.Finite,
  seatsAvailable: Schema.Finite,
  overBy: Schema.Finite,
  status: LicenceComplianceStatus,
  usageReported: Schema.Boolean,
  renewalAt: Schema.NullOr(Schema.String),
  renewalDue: Schema.Boolean,
  annualCostCents: Schema.NullOr(Schema.Finite),
  currency: Schema.NullOr(Schema.String),
  lastUsedAt: Schema.NullOr(Schema.String),
  countBasis: Schema.Literal("device"),
  notes: Schema.NullOr(Schema.String),
  updatedAt: Schema.String,
});

export const ApplicationComplianceRowSchema = Schema.Struct({
  applicationId: Schema.String,
  name: Schema.NullOr(Schema.String),
  platform: Schema.NullOr(LicensedSoftwarePlatform),
  installedDevices: Schema.Finite,
  usedLast30Days: Schema.Finite,
  usedLast90Days: Schema.Finite,
  activeSeconds: Schema.Finite,
  lastUsedAt: Schema.NullOr(Schema.String),
  lastReportedAt: Schema.NullOr(Schema.String),
  usageReported: Schema.Boolean,
  licence: Schema.NullOr(
    Schema.Struct({
      id: Schema.String,
      name: Schema.String,
      seatsOwned: Schema.Finite,
      status: LicenceComplianceStatus,
      renewalDue: Schema.Boolean,
    }),
  ),
});

export const SoftwareComplianceReportSchema = Schema.Struct({
  generatedAt: Schema.String,
  usage: Schema.Struct({
    enabled: Schema.Boolean,
    retentionDays: Schema.Finite,
    devicesReporting: Schema.Finite,
    applicationsTracked: Schema.Finite,
    lastReportedDay: Schema.NullOr(Schema.String),
  }),
  capabilities: Schema.Array(
    Schema.Struct({
      platform: ApplicationUsagePlatform,
      label: Schema.String,
      reportsUsage: Schema.Boolean,
      reason: Schema.String,
    }),
  ),
  totals: Schema.Struct({
    licences: Schema.Finite,
    overAllocated: Schema.Finite,
    unused: Schema.Finite,
    seatsOwned: Schema.Finite,
    installedDevices: Schema.Finite,
    renewalsDue: Schema.Finite,
  }),
  licences: Schema.Array(LicenceComplianceRowSchema),
  applications: Schema.Array(ApplicationComplianceRowSchema),
  applicationsTruncated: Schema.Boolean,
});

/** One application's compliance row plus the licence that matches it. */
export const ApplicationComplianceResponse = Schema.Struct({
  application: Schema.NullOr(ApplicationComplianceRowSchema),
  licence: Schema.NullOr(LicenceComplianceRowSchema),
});

export type ApplicationComplianceResponse = typeof ApplicationComplianceResponse.Type;

const normaliseKey = (value: string | null | undefined) => value?.trim().toLowerCase() ?? "";

export const licenceMatchesApplication = (
  licence: Pick<LicensedSoftwareNode, "platform" | "identifier" | "name">,
  application: Pick<InstalledApplicationSummary, "applicationId" | "name" | "platform">,
): boolean => {
  if (licence.platform !== application.platform) return false;

  const identifier = normaliseKey(licence.identifier);

  if (identifier) return normaliseKey(application.applicationId) === identifier;

  // A title without an identifier is matched by display name. That is less
  // exact than an id, so the UI shows the identifier as unset.
  return normaliseKey(application.name) === normaliseKey(licence.name);
};

const renewalDue = (renewalAt: string | null, now: Date): boolean => {
  if (!renewalAt) return false;

  const parsed = new Date(renewalAt);
  if (!Number.isFinite(parsed.getTime())) return false;

  return parsed.getTime() <= now.getTime() + 30 * DAY_MS;
};

export type BuildSoftwareComplianceInput = {
  readonly now: Date;
  readonly usageEnabled: boolean;
  readonly retentionDays: number;
  readonly devicesReportingUsage: number;
  readonly lastReportedDay: string | null;
  readonly installed: ReadonlyArray<InstalledApplicationSummary>;
  readonly usage30: ReadonlyArray<ApplicationUsageSummary>;
  readonly usage90: ReadonlyArray<ApplicationUsageSummary>;
  readonly licences: ReadonlyArray<LicensedSoftwareRecord>;
  /** True when the installed aggregate was capped before the report ran. */
  readonly installedTruncated?: boolean;
};

/**
 * Compare installed, used and licensed software.
 *
 * Applications are keyed by platform + case-insensitive id so a Windows
 * ProductCode and an Apple bundle id that happen to match cannot collide.
 */
export const buildSoftwareComplianceReport = (
  input: BuildSoftwareComplianceInput,
): SoftwareComplianceReport => {
  const usageKey = (applicationId: string, platform: LicensedSoftwarePlatform | null) =>
    `${platform ?? ""}:${applicationId.toLowerCase()}`;
  // An opt-out hides usage figures, not just the capability notice. Installed
  // inventory and licence over-allocation still work.
  const usage30 = new Map(
    (input.usageEnabled ? input.usage30 : []).map((row) => [
      usageKey(row.applicationId, row.platform),
      row,
    ]),
  );
  const usage90 = new Map(
    (input.usageEnabled ? input.usage90 : []).map((row) => [
      usageKey(row.applicationId, row.platform),
      row,
    ]),
  );

  const installedByKey = new Map<
    string,
    InstalledApplicationSummary & { readonly lastDay: string | null }
  >();

  for (const app of input.installed) {
    const key = `${app.platform}:${app.appleFamily ?? ""}:${app.applicationId.toLowerCase()}`;
    const existing = installedByKey.get(key);

    if (!existing) {
      installedByKey.set(key, {
        ...app,
        lastDay: usage90.get(usageKey(app.applicationId, app.platform))?.lastDay ?? null,
      });
      continue;
    }

    installedByKey.set(key, {
      ...existing,
      deviceCount: existing.deviceCount + app.deviceCount,
      lastReportedAt:
        !existing.lastReportedAt ||
        (app.lastReportedAt && app.lastReportedAt > existing.lastReportedAt)
          ? app.lastReportedAt
          : existing.lastReportedAt,
    });
  }

  // Usage-only applications are worth surfacing: an app can be used after the
  // inventory stopped listing it (for example a user-installed tool). They
  // cannot be matched to a licence because usage rows carry no platform.
  const installedIds = new Set(
    [...installedByKey.values()].flatMap((app) => [
      usageKey(app.applicationId, app.platform),
      app.applicationId.toLowerCase(),
    ]),
  );
  const usageOnly = (input.usageEnabled ? input.usage90 : []).filter(
    (row) =>
      !installedIds.has(usageKey(row.applicationId, row.platform)) &&
      !installedIds.has(row.applicationId.toLowerCase()),
  );

  const applications: ApplicationComplianceRow[] = [];
  const licences: LicenceComplianceRow[] = [];
  const matchedLicenceIds = new Set<string>();

  for (const licence of input.licences) {
    const matches = [...installedByKey.values()].filter((app) =>
      licenceMatchesApplication(licence, {
        applicationId: app.applicationId,
        name: app.name,
        platform: app.platform,
      }),
    );

    const installedDevices = matches.reduce((total, app) => total + app.deviceCount, 0);
    const used30 = matches.reduce(
      (total, app) =>
        total + (usage30.get(usageKey(app.applicationId, app.platform))?.deviceCount ?? 0),
      0,
    );
    const used90 = matches.reduce(
      (total, app) =>
        total + (usage90.get(usageKey(app.applicationId, app.platform))?.deviceCount ?? 0),
      0,
    );
    const lastUsedAt = matches.reduce<string | null>(
      (latest, app) =>
        app.lastDay && (!latest || app.lastDay > latest) ? app.lastDay : latest,
      null,
    );

    // Every matched app must be on a family that reports usage. A Mac
    // somewhere in the tenant must not make an iPad-only title look unused.
    const usageObserved =
      input.usageEnabled &&
      input.devicesReportingUsage > 0 &&
      matches.length > 0 &&
      matches.every(
        (app) => installedApplicationUsageCapability(app)?.reportsUsage === true,
      );
    const status: LicenceComplianceStatus =
      licence.seatsOwned <= 0
        ? "unknown"
        : installedDevices > licence.seatsOwned
          ? "over-allocated"
          : !usageObserved
            ? // Without usage data, a licence with seats and no over-allocation
              // is not called unused.
              "unknown"
            : used90 === 0
              ? "unused"
              : "compliant";

    const row: LicenceComplianceRow = {
      id: licence.id,
      name: licence.name,
      vendor: licence.vendor,
      platform: licence.platform,
      identifier: licence.identifier,
      licenseMetric: licence.licenseMetric,
      seatsOwned: licence.seatsOwned,
      installedDevices,
      usedLast30Days: used30,
      usedLast90Days: used90,
      seatsAvailable: Math.max(0, licence.seatsOwned - installedDevices),
      overBy: Math.max(0, installedDevices - licence.seatsOwned),
      status,
      usageReported: usageObserved,
      renewalAt: licence.renewalAt,
      renewalDue: renewalDue(licence.renewalAt, input.now),
      annualCostCents: licence.annualCostCents,
      currency: licence.currency,
      lastUsedAt,
      countBasis: "device",
      notes: licence.notes,
      updatedAt: licence.updatedAt,
    };

    licences.push(row);

    for (const app of matches) matchedLicenceIds.add(app.applicationId.toLowerCase());

    applications.push(
      ...matches.map((app) => ({
        applicationId: app.applicationId,
        name: app.name,
        platform: licence.platform,
        installedDevices: app.deviceCount,
        usedLast30Days:
          usage30.get(usageKey(app.applicationId, app.platform))?.deviceCount ?? 0,
        usedLast90Days:
          usage90.get(usageKey(app.applicationId, app.platform))?.deviceCount ?? 0,
        activeSeconds:
          usage30.get(usageKey(app.applicationId, app.platform))?.activeSeconds ?? 0,
        lastUsedAt: app.lastDay,
        lastReportedAt: app.lastReportedAt?.toISOString() ?? null,
        usageReported:
          input.usageEnabled &&
          input.devicesReportingUsage > 0 &&
          (installedApplicationUsageCapability(app)?.reportsUsage ?? false),
        licence: {
          id: licence.id,
          name: licence.name,
          seatsOwned: licence.seatsOwned,
          status,
          renewalDue: row.renewalDue,
        },
      })),
    );
  }

  // Applications with no matching licence are still part of the inventory;
  // the report shows them as unlicensed instead of hiding them.
  for (const app of [
    ...installedByKey.values(),
    ...usageOnly.map((row) => ({
      applicationId: row.applicationId,
      name: row.name,
      platform: row.platform,
      appleFamily: null,
      deviceCount: 0,
      lastReportedAt: null,
      lastDay: row.lastDay,
    })),
  ]) {
    if (matchedLicenceIds.has(app.applicationId.toLowerCase())) continue;

    const platformCapability = installedApplicationUsageCapability(app);

    applications.push({
      applicationId: app.applicationId,
      name: app.name,
      platform: app.platform ?? null,
      installedDevices: app.deviceCount,
      usedLast30Days:
        app.platform === null
          ? 0
          : (usage30.get(usageKey(app.applicationId, app.platform))?.deviceCount ?? 0),
      usedLast90Days:
        app.platform === null
          ? 0
          : (usage90.get(usageKey(app.applicationId, app.platform))?.deviceCount ?? 0),
      activeSeconds:
        app.platform === null
          ? 0
          : (usage30.get(usageKey(app.applicationId, app.platform))?.activeSeconds ?? 0),
      lastUsedAt: app.lastDay,
      lastReportedAt: app.lastReportedAt?.toISOString() ?? null,
      usageReported:
        input.usageEnabled &&
        input.devicesReportingUsage > 0 &&
        (platformCapability?.reportsUsage ?? false),
      licence: null,
    });
  }

  applications.sort(
    (left, right) =>
      right.installedDevices - left.installedDevices ||
      (left.name ?? left.applicationId).localeCompare(right.name ?? right.applicationId),
  );

  licences.sort(
    (left, right) =>
      Number(right.status === "over-allocated") - Number(left.status === "over-allocated") ||
      left.name.localeCompare(right.name),
  );

  return {
    generatedAt: input.now.toISOString(),
    applicationsTruncated: input.installedTruncated === true,
    usage: {
      enabled: input.usageEnabled,
      retentionDays: input.retentionDays,
      devicesReporting: input.devicesReportingUsage,
      applicationsTracked: applications.length,
      lastReportedDay: input.lastReportedDay,
    },
    capabilities: APPLICATION_USAGE_CAPABILITIES,
    totals: {
      licences: licences.length,
      overAllocated: licences.filter((row) => row.status === "over-allocated").length,
      unused: licences.filter((row) => row.status === "unused").length,
      seatsOwned: licences.reduce((total, row) => total + row.seatsOwned, 0),
      installedDevices: licences.reduce((total, row) => total + row.installedDevices, 0),
      renewalsDue: licences.filter((row) => row.renewalDue).length,
    },
    licences,
    applications,
  };
};

/** CSV for the licence report. Bundles unlicensed apps are not exported. */
export const softwareComplianceCsv = (report: SoftwareComplianceReport): string => {
  const escape = (value: string | number | null) => {
    const text = value === null ? "" : String(value);
    return /[",\n\r]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text;
  };

  const header = [
    "name",
    "vendor",
    "platform",
    "identifier",
    "licence_metric",
    "seats_owned",
    "installed_devices",
    "used_30_days",
    "used_90_days",
    "seats_available",
    "over_by",
    "status",
    "renewal_at",
    "renewal_due",
    "annual_cost_cents",
    "currency",
    "last_used_at",
    "count_basis",
    "notes",
  ];

  const rows = report.licences.map((row) =>
    [
      row.name,
      row.vendor,
      row.platform,
      row.identifier,
      row.licenseMetric,
      row.seatsOwned,
      row.installedDevices,
      row.usageReported ? row.usedLast30Days : null,
      row.usageReported ? row.usedLast90Days : null,
      row.seatsAvailable,
      row.overBy,
      row.status,
      row.renewalAt,
      row.renewalDue ? "yes" : "no",
      row.annualCostCents,
      row.currency,
      row.usageReported ? row.lastUsedAt : null,
      row.countBasis,
      row.notes,
    ]
      .map(escape)
      .join(","),
  );

  return [header.join(","), ...rows].join("\n");
};

/** A display-ready summary line for the dashboard card. */
export const softwareComplianceSummaryText = (report: SoftwareComplianceReport): string => {
  const parts = [
    report.totals.overAllocated > 0
      ? `${report.totals.overAllocated} ${report.totals.overAllocated === 1 ? "title" : "titles"} over-allocated`
      : null,
    report.totals.unused > 0
      ? `${report.totals.unused} unused`
      : null,
    report.totals.renewalsDue > 0 ? `${report.totals.renewalsDue} renewals due` : null,
  ].filter((value): value is string => value !== null);

  return parts.length > 0 ? parts.join(" · ") : "No licence issues detected.";
};

