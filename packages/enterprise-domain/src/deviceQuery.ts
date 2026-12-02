import { Schema } from "effect";
import type { CatalogueDeviceUpdateState } from "./catalogueState.js";
import type { PatchComplianceState } from "./patchPolicy.js";
import { WindowsActivationStatus } from "./deviceInventory.js";
import { isAppleWatchDevice } from "./appleWatch.js";

/**
 * The shared device query language.
 *
 * Device tables, dynamic groups and dashboard widgets all describe the same
 * thing: a set of devices. Keeping the condition schema and evaluator in one
 * place means a rule written in a group builder behaves exactly like the same
 * rule shown in a dashboard or encoded into a device-table URL.
 */

const DevicePlatform = Schema.Literals(["apple", "win", "android"]);

const DeviceStatusValue = Schema.Literals(["enrolling", "enrolled", "unenrolling", "unenrolled"]);

const DeviceHealthLevel = Schema.Literals([
  "healthy",
  "attention",
  "missing",
  "critical",
  "unknown",
]);

/**
 * Health filters extend the rollup with `stale`, which matches the stale flag
 * regardless of level. MIA devices are also stale, so `stale` includes them;
 * `missing` matches only the MIA level.
 */
export type DeviceQueryHealth = typeof DeviceHealthLevel.Type | "stale";

const DeviceFileVault = Schema.Literals(["enabled", "disabled", "unknown"]);

/**
 * Identity provider that provisioned a directory user, as recorded on
 * `user.source`. Entra covers the tenant's SSO/Graph import; `scim` is a
 * generic SCIM directory; `manual` users were created by an administrator.
 */
export const DeviceUserSource = Schema.Literals(["manual", "entra", "google", "asm", "scim"]);

export type DeviceUserSource = typeof DeviceUserSource.Type;

const TextField = Schema.Literals([
  "name",
  "model",
  "serial",
  "assetTag",
  "osEdition",
  "batteryHealth",
]);

/**
 * Conditions that read the directory users linked to a device rather than the
 * device itself. They are part of the shared query language so a dynamic group
 * can express "signed-in user's domain is …", but a caller that has no linked
 * users (for example a device-table filter) must leave `DeviceQueryDevice.users`
 * undefined: user conditions then match nothing, including `ne` ones.
 */
const UserTextField = Schema.Literals(["userEmail", "userDomain", "userName", "userExternalId"]);

const TextCondition = Schema.Struct({
  field: Schema.Union([TextField, UserTextField]),
  op: Schema.optional(Schema.Literals(["eq", "ne", "contains", "prefix"])),
  value: Schema.String,
});

const UserSourceCondition = Schema.Struct({
  field: Schema.Literal("userSource"),
  op: Schema.optional(Schema.Literals(["eq", "ne"])),
  value: DeviceUserSource,
});

const PlatformCondition = Schema.Struct({
  field: Schema.Literals(["platform", "proto"]),
  op: Schema.optional(Schema.Literals(["eq", "ne"])),
  /** `watch` narrows Apple devices to the Apple Watch family. */
  value: Schema.Union([DevicePlatform, Schema.Literal("watch")]),
});

const OsVersionCondition = Schema.Struct({
  field: Schema.Literal("osVersion"),
  op: Schema.optional(Schema.Literals(["eq", "lt", "lte", "gt", "gte"])),
  /** Dotted version string, for example `14.4.1`. */
  value: Schema.String,
});

const StatusCondition = Schema.Struct({
  field: Schema.Literal("status"),
  op: Schema.optional(Schema.Literals(["eq", "ne"])),
  value: DeviceStatusValue,
});

const HealthCondition = Schema.Struct({
  field: Schema.Literal("health"),
  op: Schema.optional(Schema.Literals(["eq", "ne"])),
  value: Schema.Union([DeviceHealthLevel, Schema.Literal("stale")]),
});

const DaysCondition = Schema.Struct({
  field: Schema.Literals(["staleDays", "enrolledDays"]),
  op: Schema.optional(Schema.Literals(["lt", "lte", "gt", "gte", "eq"])),
  value: Schema.Number,
});

const FileVaultCondition = Schema.Struct({
  field: Schema.Literal("fileVault"),
  op: Schema.optional(Schema.Literal("eq")),
  value: DeviceFileVault,
});

/**
 * Windows activation state. Only Windows devices can match: every other
 * platform has no activation state and must not be treated as unactivated.
 */
const ActivationCondition = Schema.Struct({
  field: Schema.Literal("activation"),
  op: Schema.optional(Schema.Literals(["eq", "ne"])),
  value: WindowsActivationStatus,
});

const ApplicationCondition = Schema.Struct({
  field: Schema.Literal("application"),
  /** `has` matches a bundle id or application name; `lacks` is its inverse. */
  op: Schema.optional(Schema.Literals(["has", "lacks"])),
  value: Schema.String,
});

/**
 * Membership in another device group.
 *
 * `in` matches when the device is a member of **any** listed group; `notIn`
 * matches when it is a member of **none**. Group ids are tenant-scoped and
 * resolved by the caller through {@link DeviceQueryEvaluationOptions.groupMembership}.
 * Group conditions are only offered by the dynamic-group builder; a query with
 * no group membership context (a device table, for example) never matches one.
 */
const GroupCondition = Schema.Struct({
  field: Schema.Literal("group"),
  op: Schema.optional(Schema.Literals(["in", "notIn"])),
  /** One group id or a non-empty list of ids. */
  value: Schema.Union([Schema.String, Schema.Array(Schema.String)]),
});

/**
 * A catalogue title the device has (or is assigned) and whether it is behind
 * the target release. The value is a catalogue title id or bundle id, matching
 * how the title page and application page identify the same thing.
 *
 * A device with no catalogue state or no inventory row for the title fails
 * every operator except "unknown", which is how an operator deliberately
 * targets machines whose inventory cannot answer.
 */
const CatalogueReleaseCondition = Schema.Struct({
  field: Schema.Literal("catalogueRelease"),
  op: Schema.optional(Schema.Literals(["behind", "current", "unknown"])),
  value: Schema.String,
});

/**
 * Patch compliance for one application on this device.
 *
 * The value is the catalogue application id or the bundle identifier/package
 * the inventory uses, matching how the patch page identifies a title. A device
 * whose patch state was never loaded fails every operator, so a rule cannot
 * silently match the whole fleet just because data is missing.
 */
const PatchStateCondition = Schema.Struct({
  field: Schema.Literal("patchState"),
  op: Schema.optional(
    Schema.Literals([
      "behind",
      "current",
      "unknown",
      "update-available",
      "below-minimum",
      "not-installed",
    ]),
  ),
  value: Schema.String,
});

export const DeviceCondition = Schema.Union([
  TextCondition,
  UserSourceCondition,
  PlatformCondition,
  OsVersionCondition,
  StatusCondition,
  HealthCondition,
  DaysCondition,
  FileVaultCondition,
  ActivationCondition,
  ApplicationCondition,
  GroupCondition,
  CatalogueReleaseCondition,
  PatchStateCondition,
]);

export type DeviceCondition = typeof DeviceCondition.Type;

/**
 * Every field a device condition can name. Keyed UI catalogues (icons, labels)
 * use it so a rename or typo fails to compile instead of rendering an empty
 * fallback.
 */
export type DeviceConditionField = DeviceCondition["field"];

/**
 * The tenant-scoped group ids a condition references.
 *
 * A group condition accepts a bare id for convenience, so both shapes are
 * normalised here. Every other field returns an empty list.
 */
export const deviceConditionGroupIds = (condition: DeviceCondition): ReadonlyArray<string> => {
  if (condition.field !== "group") return [];

  return Schema.is(Schema.String)(condition.value) ? [condition.value] : [...condition.value];
};

/** Every group id a query references, across all three condition lists. */
/** Whether a query references patch state that the caller must load. */
export const deviceQueryNeedsPatchStates = (query: DeviceQuery | null | undefined): boolean =>
  [...(query?.all ?? []), ...(query?.any ?? []), ...(query?.none ?? [])].some(
    (condition) => condition.field === "patchState",
  );

/** Whether a query references catalogue state that the caller must load. */
export const deviceQueryNeedsCatalogueReleases = (query: DeviceQuery | null | undefined): boolean =>
  [...(query?.all ?? []), ...(query?.any ?? []), ...(query?.none ?? [])].some(
    (condition) => condition.field === "catalogueRelease",
  );

export const deviceQueryGroupIds = (
  query: DeviceQuery | null | undefined,
): ReadonlyArray<string> => [
  ...new Set(
    [...(query?.all ?? []), ...(query?.any ?? []), ...(query?.none ?? [])].flatMap(
      deviceConditionGroupIds,
    ),
  ),
];

/**
 * All lists are optional. `all` is AND, `any` is OR, `none` is NOT. A query
 * with no conditions matches every device.
 */
export const DeviceQuery = Schema.Struct({
  version: Schema.optional(Schema.Literal(1)),
  all: Schema.optional(Schema.Array(DeviceCondition)),
  any: Schema.optional(Schema.Array(DeviceCondition)),
  none: Schema.optional(Schema.Array(DeviceCondition)),
});

export type DeviceQuery = typeof DeviceQuery.Type;

export const emptyDeviceQuery = (): DeviceQuery => ({ all: [] });

export const deviceQueryConditionCount = (query: DeviceQuery | null | undefined): number =>
  (query?.all?.length ?? 0) + (query?.any?.length ?? 0) + (query?.none?.length ?? 0);

/** Human-readable reason a query cannot be evaluated, or `null`. */
export const deviceQueryProblem = (query: DeviceQuery | null | undefined): string | null => {
  if (!query) return null;

  for (const list of [query.all ?? [], query.any ?? [], query.none ?? []])
    for (const condition of list) {
      if (Schema.is(Schema.String)(condition.value) && condition.value.trim() === "")
        return `The ${condition.field} condition needs a value`;

      if (condition.field === "group") {
        const ids = deviceConditionGroupIds(condition).filter((id) => id.trim() !== "");

        if (ids.length === 0) return "The group condition needs at least one group";

        if (ids.length !== deviceConditionGroupIds(condition).length)
          return "A group condition cannot contain an empty group id";

        continue;
      }

      if (
        (condition.field === "staleDays" || condition.field === "enrolledDays") &&
        condition.value < 0
      )
        return `${condition.field} must not be negative`;

      if (condition.field === "osVersion" && condition.value.trim() === "")
        return "The osVersion condition needs a value";
    }

  return null;
};

/** Device fields the evaluator reads. Dates may be `Date` or ISO strings. */
export type DeviceQueryDevice = {
  readonly proto?: string | null;
  readonly name?: string | null;
  readonly model?: string | null;
  readonly osVersion?: string | null;
  readonly osEdition?: string | null;
  readonly serial?: string | null;
  readonly assetTag?: string | null;
  readonly status?: string | null;
  readonly batteryHealth?: string | null;
  readonly lastSeenAt?: Date | string | null;
  readonly enrolledAt?: Date | string | null;
  readonly fileVaultStatus?: string | null;
  readonly fileVaultEnabled?: boolean | null;
  /** Windows activation state reported by the agent; null on other platforms. */
  readonly windowsActivationStatus?: string | null;
  readonly health?: {
    readonly level: typeof DeviceHealthLevel.Type;
    readonly stale: boolean;
  } | null;
  readonly applications?: ReadonlyArray<{
    readonly bundleId: string;
    readonly name?: string | null;
  }>;
  /**
   * Catalogue title state for this device. Present only when the caller loaded
   * it (dynamic groups, the device page). A missing list makes a catalogue
   * condition fail rather than treating "not loaded" as "not behind".
   */
  readonly catalogueReleases?: ReadonlyArray<{
    readonly titleId: string;
    readonly bundleId?: string | null;
    readonly state: CatalogueDeviceUpdateState;
    readonly behind: boolean;
  }>;
  /**
   * Patch compliance for this device, loaded by dynamic groups. A missing
   * list makes a patch condition fail rather than treating "not loaded" as
   * "not behind".
   */
  readonly patchStates?: ReadonlyArray<{
    readonly applicationId: string;
    readonly bundleId?: string | null;
    readonly state: PatchComplianceState;
    readonly installedVersion?: string | null;
    readonly targetVersion?: string | null;
  }>;
  /**
   * Directory users linked to the device. `undefined` means "not loaded" and
   * makes every user condition fail; an empty array means "no linked users" and
   * is a real answer (positive conditions fail, negative ones hold).
   */
  readonly users?: ReadonlyArray<DeviceQueryUser>;
};

export type DeviceQueryUser = {
  /** Present when the caller can attribute a matched condition to a person. */
  readonly id?: string;
  readonly email?: string | null;
  readonly name?: string | null;
  readonly externalId?: string | null;
  /** `manual`, `entra` or `scim`. */
  readonly source?: string | null;
};

/**
 * Materialised membership of a group referenced by a `group` condition.
 *
 * `problem` is set when the referenced group cannot be used (a circular
 * reference, or a group that no longer exists). A condition on such a group
 * never matches, and callers that evaluate a whole dynamic group must skip
 * that group rather than materialise a misleadingly empty result.
 */
export type DeviceQueryGroupMembership = {
  readonly members: ReadonlySet<string>;
  readonly problem?: string | null;
};

export type DeviceQueryEvaluationOptions = {
  /** Injectable clock so day comparisons are deterministic in tests. */
  readonly now?: Date;
  /** The device being evaluated; required to resolve `group` conditions. */
  readonly deviceId?: string;
  /**
   * Membership for every group referenced by the query, keyed by group id.
   * Callers without it (device tables, dashboards) leave group conditions
   * unanswered, so they never match.
   */
  readonly groupMembership?: ReadonlyMap<string, DeviceQueryGroupMembership>;
};

const DAY_MS = 24 * 60 * 60 * 1000;

const parseDate = (value: Date | string | null | undefined): Date | null => {
  if (value == null) return null;
  const date = value instanceof Date ? value : new Date(value);

  if (Number.isNaN(date.getTime()) || date.getTime() <= 0) return null;

  return date;
};

const normalized = (value: string | null | undefined): string | null => {
  const text = value?.trim();

  return text ? text.toLowerCase() : null;
};

const versionSegments = (value: string): number[] | null => {
  const parts = value
    .trim()
    .split(/[._-]/)
    .filter((part) => part.length > 0);

  if (parts.length === 0) return null;
  const numbers: number[] = [];

  for (const part of parts) {
    const match = part.match(/^(\d+)/);

    if (!match) return null;
    numbers.push(Number(match[1]));
  }

  return numbers;
};

/**
 * Compare two dotted versions numerically. Missing trailing segments count as
 * zero (`14.4` === `14.4.0`), so `gt`/`lt` behave the way administrators expect.
 * Returns `null` when either side is not version-like.
 */
export const compareVersionStrings = (left: string, right: string): number | null => {
  const a = versionSegments(left);
  const b = versionSegments(right);

  if (!a || !b) return null;
  const length = Math.max(a.length, b.length);

  for (let index = 0; index < length; index++) {
    const difference = (a[index] ?? 0) - (b[index] ?? 0);

    if (difference !== 0) return difference < 0 ? -1 : 1;
  }

  return 0;
};

const compareNumber = (actual: number, expected: number, op: string): boolean => {
  switch (op) {
    case "lt":
      return actual < expected;
    case "lte":
      return actual <= expected;
    case "gt":
      return actual > expected;
    case "gte":
      return actual >= expected;
    case "eq":
      return actual === expected;
    case "ne":
      return actual !== expected;
    default:
      return false;
  }
};

const textMatches = (
  actual: string | null | undefined,
  condition: { op?: string; value: string },
) => {
  const value = normalized(actual);
  const expected = normalized(condition.value);

  if (value === null || expected === null) return false;

  switch (condition.op ?? "contains") {
    case "eq":
      return value === expected;
    case "ne":
      return value !== expected;
    case "prefix":
      return value.startsWith(expected);
    case "contains":
    default:
      return value.includes(expected);
  }
};

const dayAge = (value: Date | string | null | undefined, now: Date): number | null => {
  const date = parseDate(value);

  return date ? (now.getTime() - date.getTime()) / DAY_MS : null;
};

const fileVaultState = (device: DeviceQueryDevice): "enabled" | "disabled" | "unknown" => {
  const status = normalized(device.fileVaultStatus);

  if (status === "enabled" || status === "disabled") return status;

  if (device.fileVaultEnabled === true) return "enabled";

  if (device.fileVaultEnabled === false) return "disabled";

  return "unknown";
};

/**
 * Windows activation state a condition can match.
 *
 * Non-Windows devices return `null`, not `unknown`: a Mac or Android device
 * cannot report activation, so `activation is unknown` must not sweep it into
 * the same bucket as a Windows device whose agent has not reported yet.
 */
const activationState = (device: DeviceQueryDevice): WindowsActivationStatus | null => {
  if (normalized(device.proto) !== "win") return null;

  const status = normalized(device.windowsActivationStatus);

  if (status === "activated" || status === "not-activated" || status === "unknown") return status;

  return "unknown";
};

const matchesCatalogueRelease = (
  device: DeviceQueryDevice,
  condition: Extract<DeviceCondition, { field: "catalogueRelease" }>,
) => {
  const expected = normalized(condition.value);

  if (!expected) return false;

  const entry = (device.catalogueReleases ?? []).find(
    (release) =>
      normalized(release.titleId) === expected || normalized(release.bundleId) === expected,
  );

  if (!entry) return false;

  switch (condition.op ?? "behind") {
    case "current":
      return entry.state === "current";
    case "unknown":
      return entry.state === "unknown";
    default:
      return entry.behind || entry.state === "behind";
  }
};

const matchesPatchState = (
  device: DeviceQueryDevice,
  condition: Extract<DeviceCondition, { field: "patchState" }>,
) => {
  const expected = normalized(condition.value);

  if (!expected) return false;

  const entry = (device.patchStates ?? []).find(
    (patch) =>
      normalized(patch.applicationId) === expected || normalized(patch.bundleId) === expected,
  );

  if (!entry) return false;

  switch (condition.op ?? "behind") {
    case "current":
      return entry.state === "current";
    case "unknown":
      return entry.state === "unknown";
    case "update-available":
      return entry.state === "update-available";
    case "below-minimum":
      return entry.state === "below-minimum";
    case "not-installed":
      return entry.state === "not-installed";
    default:
      return entry.state === "update-available" || entry.state === "below-minimum";
  }
};

const matchesApplication = (
  device: DeviceQueryDevice,
  condition: Extract<DeviceCondition, { field: "application" }>,
) => {
  const expected = normalized(condition.value);

  if (!expected) return false;

  const found = (device.applications ?? []).some((application) => {
    const id = normalized(application.bundleId);
    const name = normalized(application.name);

    return id === expected || name === expected || (name?.includes(expected) ?? false);
  });

  return condition.op === "lacks" ? !found : found;
};

/** The domain part of an email address, lowercased, or `null`. */
const emailDomain = (email: string | null | undefined): string | null => {
  const text = email?.trim().toLowerCase() ?? "";
  const at = text.lastIndexOf("@");

  return at > 0 && at < text.length - 1 ? text.slice(at + 1) : null;
};

/**
 * Evaluate a condition against the users linked to a device.
 *
 * Semantics (documented on `DeviceQueryUser` and in the group editor):
 * - `undefined` user data means the answer is unknown, so the condition fails
 *   (including `ne`, which would otherwise sweep in every device).
 * - Positive operators are existential: at least one linked user must match.
 *   Two user conditions in `all` therefore do not have to describe the same
 *   person.
 * - `ne` is universal: no linked user may match. A device with no linked users
 *   satisfies it, because nobody has the excluded value.
 */
const userConditionMatches = (
  device: DeviceQueryDevice,
  matches: (user: DeviceQueryUser) => boolean,
  negative: boolean,
): boolean => {
  if (device.users === undefined) return false;

  return negative ? device.users.every((user) => !matches(user)) : device.users.some(matches);
};

const matchesUserText = (
  device: DeviceQueryDevice,
  read: (user: DeviceQueryUser) => string | null | undefined,
  condition: { op?: string; value: string },
) => {
  const op = condition.op ?? "contains";

  if (op === "ne")
    return userConditionMatches(
      device,
      (user) => textMatches(read(user), { op: "eq", value: condition.value }),
      true,
    );

  return userConditionMatches(device, (user) => textMatches(read(user), condition), false);
};

type ConditionContext = {
  readonly now: Date;
  readonly deviceId?: string;
  readonly groupMembership?: ReadonlyMap<string, DeviceQueryGroupMembership>;
};

const matchesGroupCondition = (
  condition: Extract<DeviceCondition, { field: "group" }>,
  context: ConditionContext,
): boolean => {
  const ids = deviceConditionGroupIds(condition);
  const deviceId = context.deviceId;

  if (ids.length === 0 || deviceId === undefined) return false;

  // An unresolved reference is not "no members": treating it as empty would
  // make `notIn` match every device. Fail the condition and let the caller
  // skip (and report) the group instead.
  const resolved = ids.every((id) => {
    const membership = context.groupMembership?.get(id);

    return membership != null && !membership.problem;
  });

  if (!resolved) return false;

  const member = ids.some((id) => context.groupMembership?.get(id)?.members.has(deviceId));
  const op = condition.op ?? "in";

  return op === "notIn" ? !member : member;
};

const matchesCondition = (
  condition: DeviceCondition,
  device: DeviceQueryDevice,
  context: ConditionContext,
): boolean => {
  const { now } = context;

  switch (condition.field) {
    case "name":
    case "model":
    case "serial":
    case "assetTag":
    case "osEdition":
    case "batteryHealth":
      return textMatches(device[condition.field], condition);
    case "userEmail":
      return matchesUserText(device, (user) => user.email, condition);
    case "userDomain":
      return matchesUserText(device, (user) => emailDomain(user.email), condition);
    case "userName":
      return matchesUserText(device, (user) => user.name, condition);
    case "userExternalId":
      return matchesUserText(device, (user) => user.externalId, condition);
    case "userSource": {
      const expected = normalized(condition.value);
      const matches = (user: DeviceQueryUser) => normalized(user.source) === expected;

      return userConditionMatches(device, matches, condition.op === "ne");
    }

    case "platform":
    case "proto": {
      const actual = normalized(device.proto);
      const expected = normalized(condition.value);

      if (actual === null || expected === null) return false;

      if (expected === "watch") {
        const watch = isAppleWatchDevice(device);

        return condition.op === "ne" ? !watch : watch;
      }

      return condition.op === "ne" ? actual !== expected : actual === expected;
    }

    case "osVersion": {
      if (!device.osVersion) return false;
      const op = condition.op ?? "eq";

      if (op === "eq")
        return (
          normalized(device.osVersion) === normalized(condition.value) ||
          compareVersionStrings(device.osVersion, condition.value) === 0
        );
      const comparison = compareVersionStrings(device.osVersion, condition.value);

      if (comparison === null) return false;

      return compareNumber(comparison, 0, op);
    }

    case "status": {
      const actual = normalized(device.status);
      const expected = normalized(condition.value);

      if (actual === null || expected === null) return false;

      return condition.op === "ne" ? actual !== expected : actual === expected;
    }

    case "health": {
      if (condition.value === "stale") {
        const stale = Boolean(device.health?.stale);

        return condition.op === "ne" ? !stale : stale;
      }

      const matches = device.health?.level === condition.value;

      return condition.op === "ne" ? !matches : matches;
    }

    case "staleDays":
    case "enrolledDays": {
      const age = dayAge(
        condition.field === "staleDays" ? device.lastSeenAt : device.enrolledAt,
        now,
      );

      if (age === null) return false;

      return compareNumber(age, condition.value, condition.op ?? "gte");
    }

    case "fileVault":
      return fileVaultState(device) === condition.value;
    case "activation": {
      const actual = activationState(device);

      if (actual === null) return false;

      const matches = actual === condition.value;

      return condition.op === "ne" ? !matches : matches;
    }

    case "application":
      return matchesApplication(device, condition);
    case "catalogueRelease":
      return matchesCatalogueRelease(device, condition);

    case "patchState":
      return matchesPatchState(device, condition);
    case "group":
      return matchesGroupCondition(condition, context);
    default:
      return false;
  }
};

/**
 * Evaluate a query against one device snapshot. Pure: callers pass the device,
 * its derived health rollup, its installed applications and an optional clock.
 */
export const evaluateDeviceQuery = (
  query: DeviceQuery | null | undefined,
  device: DeviceQueryDevice,
  options: DeviceQueryEvaluationOptions = {},
): boolean => {
  if (!query) return true;
  const context: ConditionContext = {
    now: options.now ?? new Date(),
    ...(options.deviceId !== undefined ? { deviceId: options.deviceId } : {}),
    ...(options.groupMembership !== undefined ? { groupMembership: options.groupMembership } : {}),
  };
  const every = query.all ?? [];

  if (!every.every((condition) => matchesCondition(condition, device, context))) return false;
  const some = query.any ?? [];

  if (some.length > 0 && !some.some((condition) => matchesCondition(condition, device, context)))
    return false;
  const none = query.none ?? [];

  if (none.some((condition) => matchesCondition(condition, device, context))) return false;

  return true;
};

/** The URL/search representation used by the device table. */
const quoteValue = (value: string) =>
  /[\s"]/u.test(value) ? `"${value.replaceAll('"', String.raw`\"`)}"` : value;

const unquoteValue = (value: string) =>
  value.startsWith('"') && value.endsWith('"')
    ? value.slice(1, -1).replaceAll(String.raw`\"`, '"')
    : value;

const operatorText = (condition: DeviceCondition): string => {
  const op = condition.op;

  switch (condition.field) {
    case "platform":
    case "proto":
    case "status":
      return op === "ne" ? "is not" : "is";
    case "health":
      return op === "ne" ? "is not" : "is";
    case "application":
      return op === "lacks" ? "lacks" : "has";
    case "catalogueRelease":
      return op === "current"
        ? "is current on"
        : op === "unknown"
          ? "has unknown state for"
          : "is behind on";
    case "group":
      return op === "notIn" ? "is not in" : "is in";
    case "fileVault":
      return "is";
    case "activation":
      return op === "ne" ? "is not" : "is";
    case "staleDays":
    case "enrolledDays":
    case "osVersion": {
      switch (op ?? (condition.field === "staleDays" ? "gte" : "eq")) {
        case "lt":
          return "older than";
        case "lte":
          return "at most";
        case "gt":
          return "newer than";
        case "gte":
          return "at least";
        default:
          return "is";
      }
    }

    default:
      switch (op ?? "contains") {
        case "eq":
          return "is";
        case "ne":
          return "is not";
        case "prefix":
          return "starts with";
        default:
          return "contains";
      }
  }
};

const formatCondition = (condition: DeviceCondition): string => {
  const value =
    condition.field === "group"
      ? deviceConditionGroupIds(condition).join(",")
      : condition.field === "staleDays" || condition.field === "enrolledDays"
        ? String(condition.value)
        : condition.value;

  return `${condition.field} ${operatorText(condition)} ${quoteValue(String(value))}`;
};

/**
 * Format the AND-list as a compact human-readable query for a URL. OR/NOT lists
 * are only expressible in the structured editor, so they are left out here.
 */
export const formatDeviceQueryText = (query: DeviceQuery | null | undefined): string =>
  (query?.all ?? []).map(formatCondition).join(" and ");

type ParsedCondition = DeviceCondition | null;

const parseOperator = (field: string, operator: string, value: string): ParsedCondition => {
  const op = operator.trim().toLowerCase();

  switch (field) {
    case "platform":
    case "proto": {
      if (!Schema.is(DevicePlatform)(value)) return null;

      if (op === "is not") return { field, op: "ne", value };

      if (op === "is") return { field, op: "eq", value };

      return null;
    }

    case "status": {
      if (!Schema.is(DeviceStatusValue)(value)) return null;

      if (op === "is not") return { field, op: "ne", value };

      if (op === "is") return { field, op: "eq", value };

      return null;
    }

    case "health": {
      if (!Schema.is(DeviceHealthLevel)(value) && value !== "stale") return null;

      if (op === "is not") return { field, op: "ne", value };

      if (op === "is") return { field, op: "eq", value };

      return null;
    }

    case "osVersion": {
      if (op === "older than") return { field, op: "lt", value };

      if (op === "at most") return { field, op: "lte", value };

      if (op === "newer than") return { field, op: "gt", value };

      if (op === "at least") return { field, op: "gte", value };

      if (op === "is") return { field, op: "eq", value };

      return null;
    }

    case "staleDays":
    case "enrolledDays": {
      const days = Number(value);

      if (!Number.isFinite(days)) return null;

      if (op === "older than" || op === "more than") return { field, op: "gt", value: days };

      if (op === "at most") return { field, op: "lte", value: days };

      if (op === "newer than" || op === "less than") return { field, op: "lt", value: days };

      if (op === "at least") return { field, op: "gte", value: days };

      if (op === "is") return { field, op: "eq", value: days };

      return null;
    }

    case "fileVault": {
      if (!Schema.is(DeviceFileVault)(value)) return null;

      return op === "is" ? { field, op: "eq", value } : null;
    }

    case "activation": {
      if (!Schema.is(WindowsActivationStatus)(value)) return null;

      if (op === "is not") return { field, op: "ne", value };

      if (op === "is") return { field, op: "eq", value };

      return null;
    }

    case "application":
      if (op === "has") return { field, op: "has", value };

      if (op === "lacks") return { field, op: "lacks", value };

      return null;

    case "catalogueRelease": {
      if (op === "is behind on" || op === "behind") return { field, op: "behind", value };

      if (op === "is current on" || op === "current") return { field, op: "current", value };

      if (op === "has unknown state for" || op === "unknown")
        return { field, op: "unknown", value };

      return null;
    }

    case "group": {
      const ids = value
        .split(",")
        .map((id) => id.trim())
        .filter((id) => id !== "");

      if (ids.length === 0) return null;

      if (op === "is not in" || op === "not in") return { field, op: "notIn", value: ids };

      if (op === "is in" || op === "in") return { field, op: "in", value: ids };

      return null;
    }

    case "userSource": {
      if (!Schema.is(DeviceUserSource)(value)) return null;

      if (op === "is not") return { field, op: "ne", value };

      if (op === "is") return { field, op: "eq", value };

      return null;
    }

    case "userEmail":
    case "userDomain":
    case "userName":
    case "userExternalId":
    case "name":
    case "model":
    case "serial":
    case "assetTag":
    case "osEdition":
    case "batteryHealth":
      if (op === "is") return { field, op: "eq", value };

      if (op === "is not") return { field, op: "ne", value };

      if (op === "starts with") return { field, op: "prefix", value };

      if (op === "contains") return { field, op: "contains", value };

      return null;

    default:
      return null;
  }
};

/** Split on ` and ` outside double quotes. */
const splitAnd = (text: string): string[] => {
  const parts: string[] = [];
  let current = "";
  let quoted = false;

  for (let index = 0; index < text.length; index++) {
    const character = text[index];

    if (character === '"' && text[index - 1] !== "\\") quoted = !quoted;

    if (!quoted && text.slice(index, index + 5).toLowerCase() === " and ") {
      parts.push(current.trim());
      current = "";
      index += 4;
      continue;
    }

    current += character;
  }

  if (current.trim()) parts.push(current.trim());

  return parts;
};

/**
 * Parse the URL representation. Returns `null` for an empty string and drops
 * clauses it cannot understand rather than failing the page.
 */
export const parseDeviceQueryText = (text: string | null | undefined): DeviceQuery | null => {
  const trimmed = text?.trim();

  if (!trimmed) return null;
  const conditions: DeviceCondition[] = [];

  for (const clause of splitAnd(trimmed)) {
    // The field comes first, then the operator. Group list operators are only
    // recognised for `group`; otherwise `name is in stock` would be read as a
    // group-style `in` clause and dropped.
    const fieldMatch = clause.match(/^([A-Za-z][A-Za-z0-9]*)\s+(.+)$/);

    if (!fieldMatch) continue;
    const field = fieldMatch[1];
    const rest = fieldMatch[2];
    const operatorPattern =
      field.toLowerCase() === "group"
        ? /^(is not in|is in|not in|in)\s+(.+)$/i
        : /^(is not|is|contains|starts with|has|lacks|older than|newer than|at most|at least|more than|less than|>=|<=|>|<|=)\s+(.+)$/i;
    const match = rest.match(operatorPattern);

    if (!match) continue;
    const condition = parseOperator(field, match[1], unquoteValue(match[2].trim()));

    if (condition) conditions.push(condition);
  }

  return conditions.length ? { version: 1, all: conditions } : null;
};
