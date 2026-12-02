import { Effect } from "effect";
import { and, eq, inArray } from "drizzle-orm";
import { loadPatchDeviceStates, schema as s } from "@mattrax/enterprise-core";
import type { EnterpriseDb, PatchDeviceState } from "@mattrax/enterprise-core";
import {
  deriveDeviceHealth,
  deviceQueryNeedsCatalogueReleases,
  deviceQueryNeedsPatchStates,
  dynamicGroupDependentsOf,
  dynamicGroupRuleGroupIds,
  dynamicGroupRulesProblem,
  evaluateDynamicGroupRules,
  hasDynamicGroupConditions,
  planDynamicGroupDependencies,
} from "@mattrax/enterprise-domain";
import type {
  CatalogueDeviceState,
  DeviceQueryGroupMembership,
  DeviceQueryUser,
  DynamicGroupDependencyPlan,
  DynamicGroupSkipReason,
} from "@mattrax/enterprise-domain";
import { loadCatalogueReleaseStates } from "./catalogueReleaseState.ts";
import {
  groupIdsWithAncestors,
  loadGroupHierarchyEdges,
  syncGroupInheritance,
} from "./groupInheritance.ts";

/** The query surface these passes use; a transaction exposes the same methods. */
export type DynamicGroupDb = Pick<EnterpriseDb, "select" | "insert" | "delete" | "update">;

/**
 * How long a dynamic group's `lastEvaluatedAt` stays fresh before an unchanged
 * device check-in refreshes it. The value is shown in the group page, hover
 * card and CLI, so it must not go stale indefinitely; writing it on every poll
 * would make unrelated devices contend on the same tenant rows.
 */
export const DYNAMIC_GROUP_EVALUATED_THROTTLE_MS = 60 * 60 * 1_000;

export type DynamicGroupSyncOptions = {
  /** Injectable clock. Defaults to `new Date()`. */
  readonly now?: Date;
  /** Stale threshold used when deriving health for `health` conditions. */
  readonly staleAfterDays?: number;
  /**
   * Recompute groups whose rules reference this one. Defaults to true; a
   * caller that already drives a dependency-ordered pass disables it.
   */
  readonly propagate?: boolean;
  /** Precomputed dependency plan. Internal to a multi-group pass. */
  readonly plan?: DynamicGroupDependencyPlan;
  /**
   * Preloaded catalogue release state. A multi-group pass loads it once and
   * passes it to every group whose rules reference a catalogue title.
   */
  readonly catalogueReleases?: ReadonlyArray<CatalogueDeviceState>;
  /**
   * Preloaded patch compliance. A multi-group pass loads it once and passes it
   * to every group whose rules reference a patch state.
   */
  readonly patchStates?: ReadonlyArray<PatchDeviceState>;
};

export type DynamicGroupSyncResult = {
  readonly groupId: string;
  readonly matched: number;
  readonly added: number;
  readonly removed: number;
  readonly evaluatedAt: Date;
  /**
   * Set when the group was not evaluated at all: a circular reference, a
   * reference to a deleted group, or unreadable rules. Its materialised
   * membership is deliberately left untouched.
   */
  readonly skipped?: DynamicGroupSkipReason;
  readonly problem?: string;
};

type DeviceRow = typeof s.device.$inferSelect;

type DeclarationRow = typeof s.deviceDeclaration.$inferSelect;

type ApplicationRow = typeof s.deviceApplication.$inferSelect;

type HealthInput = Parameters<typeof deriveDeviceHealth>[0];

const endpointProtectionRequiredFor = (
  db: DynamicGroupDb,
  organizationId: string,
): Effect.Effect<boolean, unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ requireEndpointProtection: s.securitySettings.requireEndpointProtection })
      .from(s.securitySettings)
      .where(eq(s.securitySettings.organizationId, organizationId))
      .limit(1);

    return rows[0]?.requireEndpointProtection ?? false;
  });

const healthForDevice = (
  device: DeviceRow,
  declarations: ReadonlyArray<DeclarationRow>,
  now: Date,
  staleAfterDays: number | undefined,
  endpointProtectionRequired: boolean,
): ReturnType<typeof deriveDeviceHealth> => {
  const input: HealthInput = {
    status: device.status,
    lastSeenAt: device.lastSeenAt,
    declarations,
    diskTotal: device.diskTotal,
    diskUsed: device.diskUsed,
    proto: device.proto,
    model: device.model,
    osEdition: device.osEdition,
    fileVaultEnabled: device.fileVaultEnabled,
    batteryHealth: device.batteryHealth,
    // Keep dynamic-group health aligned with the device table: omitting the
    // Windows security report made a BitLocker-off device "healthy" here but
    // "attention" in search and dashboards.
    bitLockerEnabled: device.bitLockerEnabled,
    bitLockerStatus: device.bitLockerStatus,
    tpmVersion: device.tpmVersion,
    secureBootState: device.secureBootState,
    domainName: device.domainName,
    entraDeviceId: device.entraDeviceId,
    windowsSecurityReported: device.securityUpdatedAt != null,
    // Keep health-based dynamic groups aligned with the device table: omitting
    // endpoint-protection evidence made an unprotected device match health
    // conditions it would fail elsewhere.
    endpointProtectionRequired,
    endpointSecurityReportedAt: device.endpointSecurityCheckedInAt,
    endpointSecurityInstalled: device.endpointSecurityInstalled,
    endpointSecurityRunning: device.endpointSecurityRunning,
    endpointSecuritySignature: device.endpointSecuritySignature,
    endpointSecurityProductKnown: device.endpointSecurityProductKnown,
    endpointSecurityProduct: device.endpointSecurityProduct,
    endpointSecurityLastDetectionAt: device.endpointSecurityLastDetectionAt,
    endpointSecurityLastDetectionSeverity: device.endpointSecurityLastDetectionSeverity,
    now,
  };

  return deriveDeviceHealth(staleAfterDays === undefined ? input : { ...input, staleAfterDays });
};

const deviceSnapshot = (
  device: DeviceRow,
  health: ReturnType<typeof deriveDeviceHealth>,
  applications: ReadonlyArray<{ bundleId: string; name: string | null }> = [],
  users: ReadonlyArray<DeviceQueryUser> = [],
  catalogueReleases: ReadonlyArray<{
    titleId: string;
    bundleId: string | null;
    state: CatalogueDeviceState["state"];
    behind: boolean;
  }> = [],
  patchStates: ReadonlyArray<{
    applicationId: string;
    bundleId: string | null;
    state: PatchDeviceState["state"];
    installedVersion: string | null;
    targetVersion: string | null;
  }> = [],
) => ({
  name: device.name,
  proto: device.proto,
  model: device.model,
  osVersion: device.osVersion,
  osEdition: device.osEdition,
  serial: device.serial,
  assetTag: device.assetTag,
  status: device.status,
  batteryHealth: device.batteryHealth,
  lastSeenAt: device.lastSeenAt,
  enrolledAt: device.enrolledAt,
  fileVaultEnabled: device.fileVaultEnabled,
  windowsActivationStatus: device.windowsActivationStatus,
  applications,
  catalogueReleases,
  patchStates,
  // An empty array is a real answer ("no linked users") and makes positive user
  // conditions fail while `ne` ones hold. Passing `undefined` would mean the
  // data was never loaded.
  users,
  health: { level: health.level, stale: health.stale },
});

const declarationsByDevice = (rows: ReadonlyArray<DeclarationRow>) => {
  const map = new Map<string, DeclarationRow[]>();

  for (const row of rows) {
    const list = map.get(row.deviceId) ?? [];
    list.push(row);
    map.set(row.deviceId, list);
  }

  return map;
};

/**
 * Load the declarations needed for health derivation. Dynamic groups evaluate
 * health in application code, so this is intentionally a tenant-scoped bulk
 * read rather than a query per device.
 */
const loadDeclarations = (db: DynamicGroupDb, deviceIds: ReadonlyArray<string>) =>
  deviceIds.length === 0
    ? Effect.succeed([])
    : db
        .select()
        .from(s.deviceDeclaration)
        .where(inArray(s.deviceDeclaration.deviceId, [...deviceIds]));

const loadTenantDevices = (db: DynamicGroupDb, organizationId: string) =>
  db.select().from(s.device).where(eq(s.device.organizationId, organizationId));

const loadApplications = (
  db: DynamicGroupDb,
  organizationId: string,
  deviceIds: ReadonlyArray<string>,
) =>
  deviceIds.length === 0
    ? Effect.succeed([])
    : db
        .select({
          deviceId: s.deviceApplication.deviceId,
          bundleId: s.deviceApplication.bundleId,
          name: s.deviceApplication.name,
        })
        .from(s.deviceApplication)
        .where(
          and(
            eq(s.deviceApplication.organizationId, organizationId),
            inArray(s.deviceApplication.deviceId, [...deviceIds]),
          ),
        );

const applicationsByDevice = (
  rows: ReadonlyArray<Pick<ApplicationRow, "deviceId" | "bundleId" | "name">>,
) => {
  const map = new Map<string, Array<{ bundleId: string; name: string | null }>>();

  for (const row of rows) {
    const list = map.get(row.deviceId) ?? [];
    list.push({ bundleId: row.bundleId, name: row.name });
    map.set(row.deviceId, list);
  }

  return map;
};

const catalogueReleasesByDevice = (
  states: ReadonlyArray<CatalogueDeviceState>,
): Map<
  string,
  Array<{
    titleId: string;
    bundleId: string | null;
    state: CatalogueDeviceState["state"];
    behind: boolean;
  }>
> => {
  const map = new Map<
    string,
    Array<{
      titleId: string;
      bundleId: string | null;
      state: CatalogueDeviceState["state"];
      behind: boolean;
    }>
  >();

  for (const state of states) {
    if (!state.titleId) continue;

    const list = map.get(state.deviceId) ?? [];

    list.push({
      titleId: state.titleId,
      bundleId: state.bundleId,
      state: state.state,
      behind: state.behind,
    });
    map.set(state.deviceId, list);
  }

  return map;
};

const patchStatesByDevice = (
  states: ReadonlyArray<PatchDeviceState>,
): Map<
  string,
  Array<{
    applicationId: string;
    bundleId: string | null;
    state: PatchDeviceState["state"];
    installedVersion: string | null;
    targetVersion: string | null;
  }>
> => {
  const map = new Map<
    string,
    Array<{
      applicationId: string;
      bundleId: string | null;
      state: PatchDeviceState["state"];
      installedVersion: string | null;
      targetVersion: string | null;
    }>
  >();

  for (const state of states) {
    const list = map.get(state.deviceId) ?? [];

    list.push({
      applicationId: state.applicationId,
      bundleId: state.bundleId,
      state: state.state,
      installedVersion: state.installedVersion,
      targetVersion: state.targetVersion,
    });
    map.set(state.deviceId, list);
  }

  return map;
};

/**
 * Directory users linked to devices, for user conditions.
 *
 * Disabled users are omitted: a leaver keeps their row (directory sync marks
 * them disabled), but no longer represents the person using the device, and the
 * policy resolver already ignores them. Tenant filters on both sides keep a
 * stale cross-tenant link inert.
 */
const loadDeviceUsers = (
  db: DynamicGroupDb,
  organizationId: string,
  deviceIds: ReadonlyArray<string>,
) =>
  deviceIds.length === 0
    ? Effect.succeed([])
    : db
        .select({
          deviceId: s.deviceUser.deviceId,
          userId: s.user.id,
          email: s.user.email,
          name: s.user.name,
          externalId: s.user.externalId,
          source: s.user.source,
        })
        .from(s.deviceUser)
        .innerJoin(s.user, eq(s.user.id, s.deviceUser.userId))
        .where(
          and(
            eq(s.deviceUser.organizationId, organizationId),
            eq(s.user.organizationId, organizationId),
            eq(s.user.disabled, false),
            inArray(s.deviceUser.deviceId, [...deviceIds]),
          ),
        );

const usersByDevice = (
  rows: ReadonlyArray<{
    deviceId: string;
    userId: string;
    email: string;
    name: string;
    externalId: string | null;
    source: string;
  }>,
) => {
  const map = new Map<string, Array<DeviceQueryUser>>();

  for (const row of rows) {
    const list = map.get(row.deviceId) ?? [];
    list.push({
      id: row.userId,
      email: row.email,
      name: row.name,
      externalId: row.externalId,
      source: row.source,
    });
    map.set(row.deviceId, list);
  }

  return map;
};

/** Devices an operator explicitly excluded from a group. */
const loadDeviceExclusions = (db: DynamicGroupDb, groupId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ targetId: s.groupExclusion.targetId })
      .from(s.groupExclusion)
      .where(and(eq(s.groupExclusion.groupId, groupId), eq(s.groupExclusion.target, "device")));

    return new Set(rows.map((row) => row.targetId));
  });

/**
 * People an operator explicitly excluded from a group. Their `device_user`
 * links are ignored when this group's rules are evaluated, so a device is not
 * pulled in by a person the group excludes. If another, non-excluded person
 * links the same device, the device can still match.
 */
const loadUserExclusions = (db: DynamicGroupDb, groupId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ targetId: s.groupExclusion.targetId })
      .from(s.groupExclusion)
      .where(and(eq(s.groupExclusion.groupId, groupId), eq(s.groupExclusion.target, "user")));

    return new Set(rows.map((row) => row.targetId));
  });

/** Drop people whose link this group ignores. */
const withoutExcludedUsers = (
  users: ReadonlyArray<DeviceQueryUser>,
  excluded: ReadonlySet<string>,
): Array<DeviceQueryUser> =>
  excluded.size === 0 ? [...users] : users.filter((user) => !user.id || !excluded.has(user.id));

/**
 * Tenant-scoped group nodes for the reference graph. Manual groups are
 * included because a rule may reference one, but they contribute no edges.
 */
const loadTenantGroupNodes = (db: DynamicGroupDb, organizationId: string) =>
  db
    .select({
      id: s.enterpriseGroup.id,
      kind: s.enterpriseGroup.kind,
      rules: s.enterpriseGroup.rules,
    })
    .from(s.enterpriseGroup)
    .where(eq(s.enterpriseGroup.organizationId, organizationId));

/**
 * Plan the tenant's dynamic groups from both rule references and nesting.
 *
 * Inheritance edges matter twice: a parent's membership includes its children
 * (so a child must be computed first), and a rule naming an ancestor closes a
 * loop across the two edge kinds.
 */
const loadDependencyPlan = (db: DynamicGroupDb, organizationId: string) =>
  Effect.gen(function* () {
    const nodes = yield* loadTenantGroupNodes(db, organizationId);
    const edges = yield* loadGroupHierarchyEdges(db, organizationId);

    return planDynamicGroupDependencies(
      nodes.map((node) => ({ id: node.id, rules: node.kind === "dynamic" ? node.rules : null })),
      edges,
    );
  });

/**
 * Materialised membership of the referenced groups, keyed by id.
 *
 * The group ids are re-checked against the tenant before the membership read,
 * so a rule that names another tenant's group resolves to a missing reference
 * (a skip) instead of leaking that group's devices. A referenced group that
 * exists with no members gets an empty set, which is a real answer.
 */
const loadGroupMemberships = (
  db: DynamicGroupDb,
  organizationId: string,
  groupIds: ReadonlyArray<string>,
) =>
  Effect.gen(function* () {
    const unique = [...new Set(groupIds)];

    if (unique.length === 0) return new Map<string, DeviceQueryGroupMembership>();

    const groups = yield* db
      .select({ id: s.enterpriseGroup.id })
      .from(s.enterpriseGroup)
      .where(
        and(
          eq(s.enterpriseGroup.organizationId, organizationId),
          inArray(s.enterpriseGroup.id, unique),
        ),
      );

    if (groups.length === 0) return new Map<string, DeviceQueryGroupMembership>();

    const ids = groups.map((group) => group.id);

    const rows = yield* db
      .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
      .from(s.groupDevice)
      .where(inArray(s.groupDevice.groupId, ids));

    const members = new Map<string, Set<string>>(ids.map((id) => [id, new Set<string>()]));

    for (const row of rows) members.get(row.groupId)?.add(row.deviceId);

    return new Map<string, DeviceQueryGroupMembership>(
      [...members].map(([id, deviceIds]) => [id, { members: deviceIds }]),
    );
  });

/**
 * Membership a single-device pass needs: only whether that device is in each
 * relevant group. Keeping this to a per-device answer avoids loading every
 * member of every group on a check-in.
 */
const deviceGroupMemberships = (
  groupIds: ReadonlyArray<string>,
  deviceId: string,
  memberGroupIds: ReadonlySet<string>,
): Map<string, { members: Set<string> }> =>
  new Map(
    [...new Set(groupIds)].map((id) => [
      id,
      { members: memberGroupIds.has(id) ? new Set([deviceId]) : new Set<string>() },
    ]),
  );

/**
 * Recompute one dynamic group without touching groups that reference it.
 *
 * Only rows with `group_device.source = 'dynamic'` are replaced. A manually
 * added device stays in the group even when the rules no longer match it, which
 * gives administrators explicit exceptions without a separate table.
 *
 * Callers must pass the tenant id; the group lookup and every write is scoped by
 * it so a crafted group id cannot cross tenants.
 *
 * A group whose rule graph contains a cycle or a missing reference is skipped:
 * its current membership is left untouched and the reason is returned. That is
 * deliberate — evaluating it against an unresolved dependency would silently
 * remove members.
 */
const syncDynamicGroupOnly = (
  db: DynamicGroupDb,
  organizationId: string,
  groupId: string,
  options: DynamicGroupSyncOptions = {},
) =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();

    const [group] = yield* db
      .select()
      .from(s.enterpriseGroup)
      .where(
        and(
          eq(s.enterpriseGroup.id, groupId),
          eq(s.enterpriseGroup.organizationId, organizationId),
        ),
      )
      .limit(1);

    if (!group) return { groupId, matched: 0, added: 0, removed: 0, evaluatedAt: now };

    // Manual groups never own dynamic rows. Clearing them here also covers a
    // kind change from dynamic to manual.
    if (group.kind !== "dynamic") {
      const removed = yield* db
        .delete(s.groupDevice)
        .where(and(eq(s.groupDevice.groupId, groupId), eq(s.groupDevice.source, "dynamic")));

      return {
        groupId,
        matched: 0,
        added: 0,
        removed: Array.isArray(removed) ? removed.length : 0,
        evaluatedAt: now,
      };
    }

    const rules = group.rules;

    const plan = options.plan ?? (yield* loadDependencyPlan(db, organizationId));

    // A circular or unresolved reference must skip the group, not clear it: an
    // empty referenced membership makes `notIn` match and would silently
    // change who is in the group.
    const referenceProblem = plan.problems.get(groupId);

    if (referenceProblem)
      return {
        groupId,
        matched: 0,
        added: 0,
        removed: 0,
        evaluatedAt: now,
        skipped: referenceProblem.reason,
        problem: referenceProblem.message,
      };

    // Invalid rules should have been rejected on write. Leave the existing
    // membership untouched rather than silently removing baselines. A
    // version-valid rule set with no conditions is well defined: it matches
    // nothing, so recomputing clears dynamic rows.
    if (!rules || rules.version !== 1)
      return { groupId, matched: 0, added: 0, removed: 0, evaluatedAt: now };

    if (hasDynamicGroupConditions(rules) && dynamicGroupRulesProblem(rules) !== null)
      return { groupId, matched: 0, added: 0, removed: 0, evaluatedAt: now };

    // Referenced memberships are read after the dependency-ordered pass (or
    // the previous materialisation for a single-group sync), so a referencing
    // group always evaluates the referenced group's current members.
    const groupMembership = yield* loadGroupMemberships(
      db,
      organizationId,
      dynamicGroupRuleGroupIds(rules),
    );

    const devices = yield* loadTenantDevices(db, organizationId);
    const endpointProtectionRequired = yield* endpointProtectionRequiredFor(db, organizationId);

    const declarations = yield* loadDeclarations(
      db,
      devices.map((device) => device.id),
    );

    const declarationsFor = declarationsByDevice(declarations);

    const applicationRows = yield* loadApplications(
      db,
      organizationId,
      devices.map((device) => device.id),
    );

    const userRows = yield* loadDeviceUsers(
      db,
      organizationId,
      devices.map((device) => device.id),
    );

    const excluded = yield* loadDeviceExclusions(db, groupId);
    const excludedUsers = yield* loadUserExclusions(db, groupId);

    const applications = applicationsByDevice(applicationRows);
    const users = usersByDevice(userRows);

    const catalogueStates = deviceQueryNeedsCatalogueReleases(rules)
      ? (options.catalogueReleases ??
        (yield* loadCatalogueReleaseStates(db, { organizationId, now })))
      : [];
    const catalogueReleases = catalogueReleasesByDevice(catalogueStates);

    const patchStates = deviceQueryNeedsPatchStates(rules)
      ? (options.patchStates ??
        (yield* loadPatchDeviceStates(db, organizationId, {
          deviceIds: devices.map((device) => device.id),
        })))
      : [];
    const patchReleases = patchStatesByDevice(patchStates);

    const matching = new Set<string>();

    for (const device of devices) {
      // An explicit exclusion wins over rule matches and manual membership.
      if (excluded.has(device.id)) continue;

      const health = healthForDevice(
        device,
        declarationsFor.get(device.id) ?? [],
        now,
        options.staleAfterDays,
        endpointProtectionRequired,
      );

      if (
        evaluateDynamicGroupRules(
          rules,
          deviceSnapshot(
            device,
            health,
            applications.get(device.id) ?? [],
            withoutExcludedUsers(users.get(device.id) ?? [], excludedUsers),
            catalogueReleases.get(device.id) ?? [],
            patchReleases.get(device.id) ?? [],
          ),
          { now, deviceId: device.id, groupMembership },
        )
      )
        matching.add(device.id);
    }

    const links = yield* db.select().from(s.groupDevice).where(eq(s.groupDevice.groupId, groupId));

    const manual = new Set(
      links.filter((link) => link.source !== "dynamic").map((link) => link.deviceId),
    );

    const existingDynamic = new Set(
      links.filter((link) => link.source === "dynamic").map((link) => link.deviceId),
    );

    // A manual row wins over a rule match; never insert a duplicate primary key.
    const desired = new Set([...matching].filter((deviceId) => !manual.has(deviceId)));
    const toAdd = [...desired].filter((deviceId) => !existingDynamic.has(deviceId));
    const toRemove = [...existingDynamic].filter((deviceId) => !desired.has(deviceId));

    // A device that is currently only inherited from a child group may also be
    // a rule match. Promote the row to `dynamic` so removing the child edge
    // later does not drop a device the rules still select. Nested rows would
    // otherwise block the insert through the membership primary key.
    const nested = new Set(
      links.filter((link) => link.source === "nested").map((link) => link.deviceId),
    );

    const toPromote = toAdd.filter((deviceId) => nested.has(deviceId));
    const toInsert = toAdd.filter((deviceId) => !nested.has(deviceId));

    if (toRemove.length > 0)
      yield* db
        .delete(s.groupDevice)
        .where(
          and(
            eq(s.groupDevice.groupId, groupId),
            eq(s.groupDevice.source, "dynamic"),
            inArray(s.groupDevice.deviceId, toRemove),
          ),
        );

    if (toPromote.length > 0)
      yield* db
        .update(s.groupDevice)
        .set({ source: "dynamic" })
        .where(
          and(
            eq(s.groupDevice.groupId, groupId),
            eq(s.groupDevice.source, "nested"),
            inArray(s.groupDevice.deviceId, toPromote),
          ),
        );

    if (toInsert.length > 0)
      yield* db
        .insert(s.groupDevice)
        .ignore()
        .values(toInsert.map((deviceId) => ({ groupId, deviceId, source: "dynamic" as const })));

    yield* db
      .update(s.enterpriseGroup)
      .set({ lastEvaluatedAt: now })
      .where(
        and(
          eq(s.enterpriseGroup.id, groupId),
          eq(s.enterpriseGroup.organizationId, organizationId),
        ),
      );

    // A parent group includes this group's members, so a change here changes
    // every enclosing group too.
    yield* syncGroupInheritance(db, organizationId, groupId);

    return {
      groupId,
      matched: desired.size,
      added: toAdd.length,
      removed: toRemove.length,
      evaluatedAt: now,
    };
  });

/**
 * Recompute a group that rules reference, in dependency order.
 *
 * Called after any membership change that a `group` criterion can observe:
 * a manual add/remove or exclusion, a directory sync, a dynamic recompute, a
 * group delete, or a nested-edge change. Only the transitive dependents are
 * recomputed, so an ordinary group edit does not rescan unrelated dynamics.
 *
 * The shared plan makes the order correct in one pass: a group is evaluated
 * only after every group it names. Groups in a cycle (or depending on one) are
 * skipped by `syncDynamicGroupOnly`.
 */
export const syncDynamicGroupDependents = (
  db: DynamicGroupDb,
  organizationId: string,
  changedGroupId: string,
  options: DynamicGroupSyncOptions = {},
) =>
  Effect.gen(function* () {
    const plan = options.plan ?? (yield* loadDependencyPlan(db, organizationId));

    // A parent's membership changes when one of its children does, even though
    // the parent's own rows were not written directly. Treat the whole ancestor
    // chain as changed so a rule referencing a parent follows too.
    const changed = yield* groupIdsWithAncestors(db, organizationId, changedGroupId);
    const dependents = new Set<string>();

    for (const groupId of changed)
      for (const dependent of dynamicGroupDependentsOf(plan, groupId)) dependents.add(dependent);

    const results: DynamicGroupSyncResult[] = [];
    const scheduled = new Set(plan.order);
    const now = options.now ?? new Date();

    for (const groupId of plan.order)
      if (dependents.has(groupId))
        results.push(
          yield* syncDynamicGroupOnly(db, organizationId, groupId, {
            ...options,
            plan,
            propagate: false,
          }),
        );

    // A dependent that cannot run (a legacy cycle, or a deleted reference) is
    // still reported. Dropping it from the result would hide the skip.
    for (const groupId of dependents) {
      if (scheduled.has(groupId)) continue;
      const problem = plan.problems.get(groupId);

      if (!problem) continue;

      results.push({
        groupId,
        matched: 0,
        added: 0,
        removed: 0,
        evaluatedAt: now,
        skipped: problem.reason,
        problem: problem.message,
      });
    }

    return results;
  });

/**
 * Recompute a single dynamic group and every group that references it.
 *
 * The returned result describes `groupId` only; dependents are refreshed so a
 * group criterion sees the change immediately rather than on the next daily
 * pass.
 */
export const syncDynamicGroup = (
  db: DynamicGroupDb,
  organizationId: string,
  groupId: string,
  options: DynamicGroupSyncOptions = {},
) =>
  Effect.gen(function* () {
    const plan = options.plan ?? (yield* loadDependencyPlan(db, organizationId));

    const result = yield* syncDynamicGroupOnly(db, organizationId, groupId, {
      ...options,
      plan,
    });

    if (options.propagate !== false)
      yield* syncDynamicGroupDependents(db, organizationId, groupId, {
        ...options,
        plan,
      });

    return result;
  });

/**
 * Recompute every dynamic group of one tenant in dependency order. Used by
 * group create/update and daily maintenance.
 */
export const syncDynamicGroupsForTenant = (
  db: DynamicGroupDb,
  organizationId: string,
  options: DynamicGroupSyncOptions = {},
) =>
  Effect.gen(function* () {
    const nodes = yield* loadTenantGroupNodes(db, organizationId);
    const edges = yield* loadGroupHierarchyEdges(db, organizationId);
    const plan = planDynamicGroupDependencies(
      nodes.map((node) => ({ id: node.id, rules: node.kind === "dynamic" ? node.rules : null })),
      edges,
    );

    const results: DynamicGroupSyncResult[] = [];
    const now = options.now ?? new Date();
    const catalogueReleases =
      options.catalogueReleases ??
      (nodes.some(
        (node) =>
          node.kind === "dynamic" &&
          node.rules !== null &&
          deviceQueryNeedsCatalogueReleases(node.rules),
      )
        ? yield* loadCatalogueReleaseStates(db, { organizationId, now })
        : []);
    const patchStates =
      options.patchStates ??
      (nodes.some(
        (node) =>
          node.kind === "dynamic" && node.rules !== null && deviceQueryNeedsPatchStates(node.rules),
      )
        ? yield* loadPatchDeviceStates(db, organizationId)
        : []);

    for (const groupId of plan.order)
      results.push(
        yield* syncDynamicGroupOnly(db, organizationId, groupId, {
          ...options,
          plan,
          propagate: false,
          catalogueReleases,
          patchStates,
        }),
      );

    // Report skipped groups instead of dropping them from the count, so a
    // circular reference is visible in maintenance telemetry.
    for (const node of nodes) {
      if (node.kind !== "dynamic") continue;
      const problem = plan.problems.get(node.id);

      if (!problem) continue;

      results.push({
        groupId: node.id,
        matched: 0,
        added: 0,
        removed: 0,
        evaluatedAt: now,
        skipped: problem.reason,
        problem: problem.message,
      });
    }

    return results;
  });

/**
 * Cheap device-driven update: evaluate the tenant's dynamic rules for one
 * device instead of rescanning the fleet. This keeps an MDM check-in bounded by
 * the number of dynamic groups in the tenant, not by the number of devices.
 */
export const syncDynamicGroupsForDevice = (
  db: DynamicGroupDb,
  organizationId: string,
  deviceId: string,
  options: DynamicGroupSyncOptions = {},
) =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();

    const [device] = yield* db
      .select()
      .from(s.device)
      .where(and(eq(s.device.id, deviceId), eq(s.device.organizationId, organizationId)))
      .limit(1);

    if (!device) return [];

    const groups = yield* db
      .select()
      .from(s.enterpriseGroup)
      .where(
        and(
          eq(s.enterpriseGroup.organizationId, organizationId),
          eq(s.enterpriseGroup.kind, "dynamic"),
        ),
      );

    if (groups.length === 0) return [];

    const nodes = yield* loadTenantGroupNodes(db, organizationId);
    const edges = yield* loadGroupHierarchyEdges(db, organizationId);
    const plan = planDynamicGroupDependencies(
      nodes.map((node) => ({ id: node.id, rules: node.kind === "dynamic" ? node.rules : null })),
      edges,
    );
    const groupsById = new Map(groups.map((group) => [group.id, group]));

    // Skipped groups (a cycle or a missing reference) are deliberately absent:
    // a device check-in must not clear their membership.
    const scheduled = plan.order.flatMap((groupId) => {
      const group = groupsById.get(groupId);

      return group ? [group] : [];
    });

    if (scheduled.length === 0) return [];

    const declarations = yield* loadDeclarations(db, [device.id]);
    const endpointProtectionRequired = yield* endpointProtectionRequiredFor(db, organizationId);

    const applicationRows = yield* loadApplications(db, organizationId, [device.id]);

    const userRows = yield* loadDeviceUsers(db, organizationId, [device.id]);

    const exclusionRows = yield* db
      .select({ groupId: s.groupExclusion.groupId })
      .from(s.groupExclusion)
      .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupExclusion.groupId))
      .where(
        and(
          eq(s.enterpriseGroup.organizationId, organizationId),
          eq(s.groupExclusion.target, "device"),
          eq(s.groupExclusion.targetId, device.id),
        ),
      );

    const userExclusionRows = groups.length
      ? yield* db
          .select({
            groupId: s.groupExclusion.groupId,
            targetId: s.groupExclusion.targetId,
          })
          .from(s.groupExclusion)
          .where(
            and(
              eq(s.groupExclusion.target, "user"),
              inArray(
                s.groupExclusion.groupId,
                groups.map((group) => group.id),
              ),
            ),
          )
      : [];

    const exclusionsByGroup = new Map<string, Set<string>>();

    for (const row of userExclusionRows) {
      const set = exclusionsByGroup.get(row.groupId) ?? new Set<string>();

      set.add(row.targetId);
      exclusionsByGroup.set(row.groupId, set);
    }

    const applications = applicationsByDevice(applicationRows);
    const users = usersByDevice(userRows);
    const catalogueStates = scheduled.some(
      (group) => group.rules !== null && deviceQueryNeedsCatalogueReleases(group.rules),
    )
      ? (options.catalogueReleases ??
        (yield* loadCatalogueReleaseStates(db, { organizationId, deviceId, now })))
      : [];
    const catalogueReleases = catalogueReleasesByDevice(catalogueStates);
    const patchStates = scheduled.some(
      (group) => group.rules !== null && deviceQueryNeedsPatchStates(group.rules),
    )
      ? (options.patchStates ??
        (yield* loadPatchDeviceStates(db, organizationId, { deviceIds: [deviceId] })))
      : [];
    const patchReleases = patchStatesByDevice(patchStates);
    const excludedGroups = new Set(exclusionRows.map((row) => row.groupId));

    const health = healthForDevice(
      device,
      declarations,
      now,
      options.staleAfterDays,
      endpointProtectionRequired,
    );

    const links = yield* db
      .select()
      .from(s.groupDevice)
      .where(eq(s.groupDevice.deviceId, deviceId));

    // Manual (and stale directory) rows are explicit exceptions that a rule
    // recompute must not override. A nested row is not: the device is inherited
    // and may also match the rules, in which case the row is promoted below.
    const manualGroups = new Set(
      links
        .filter((link) => link.source === "manual" || link.source === "directory")
        .map((link) => link.groupId),
    );

    const nestedGroups = new Set(
      links.filter((link) => link.source === "nested").map((link) => link.groupId),
    );

    const dynamicGroups = new Set(
      links.filter((link) => link.source === "dynamic").map((link) => link.groupId),
    );

    const results: DynamicGroupSyncResult[] = [];
    const toAdd: string[] = [];
    const toPromote: string[] = [];
    const toRemove: string[] = [];

    // Only "is this device a member" matters for this pass, so the map holds a
    // single id per group instead of the whole membership. Every tenant group
    // is included because a referenced group may be a manual parent whose
    // membership is derived from a dynamic child.
    const groupMembership = deviceGroupMemberships(
      nodes.map((node) => node.id),
      device.id,
      new Set(links.map((link) => link.groupId)),
    );

    // Nesting is materialised after the loop, but a group that watches a parent
    // must see the parent's new union now. These maps let each decided row
    // update its ancestors in memory.
    const parents = new Map<string, Array<string>>();
    const children = new Map<string, Array<string>>();

    for (const edge of edges) {
      const parentList = parents.get(edge.childId) ?? [];

      parentList.push(edge.parentId);
      parents.set(edge.childId, parentList);

      const childList = children.get(edge.parentId) ?? [];

      childList.push(edge.childId);
      children.set(edge.parentId, childList);
    }

    // A non-nested row is the group's own membership; a nested row is derived
    // from a child and is recomputed here.
    const ownGroups = new Set(
      links.filter((link) => link.source !== "nested").map((link) => link.groupId),
    );

    const setMembership = (groupId: string, member: boolean) => {
      const membership = groupMembership.get(groupId);

      if (!membership) return;

      if (member) membership.members.add(device.id);
      else membership.members.delete(device.id);
    };

    const refreshAncestors = (groupId: string, seen = new Set<string>()) => {
      for (const parent of parents.get(groupId) ?? []) {
        if (seen.has(parent)) continue;

        seen.add(parent);

        const member =
          ownGroups.has(parent) ||
          (children.get(parent) ?? []).some((child) =>
            groupMembership.get(child)?.members.has(device.id),
          );

        setMembership(parent, member);
        refreshAncestors(parent, seen);
      }
    };

    for (const group of scheduled) {
      const rules = group.rules;

      if (!rules || rules.version !== 1) continue;

      if (hasDynamicGroupConditions(rules) && dynamicGroupRulesProblem(rules) !== null) continue;

      const matches =
        !manualGroups.has(group.id) &&
        !excludedGroups.has(group.id) &&
        evaluateDynamicGroupRules(
          rules,
          deviceSnapshot(
            device,
            health,
            applications.get(device.id) ?? [],
            withoutExcludedUsers(
              users.get(device.id) ?? [],
              exclusionsByGroup.get(group.id) ?? new Set<string>(),
            ),
            catalogueReleases.get(device.id) ?? [],
            patchReleases.get(device.id) ?? [],
          ),
          { now, deviceId: device.id, groupMembership },
        );

      const isDynamicMember = dynamicGroups.has(group.id);
      const isNestedMember = nestedGroups.has(group.id);
      const remainsMember =
        manualGroups.has(group.id) || isNestedMember || (matches && !excludedGroups.has(group.id));

      setMembership(group.id, remainsMember);
      refreshAncestors(group.id);

      if (matches && !isDynamicMember) (isNestedMember ? toPromote : toAdd).push(group.id);

      if (!matches && isDynamicMember) toRemove.push(group.id);
      results.push({
        groupId: group.id,
        matched: matches ? 1 : 0,
        added: matches && !isDynamicMember ? 1 : 0,
        removed: !matches && isDynamicMember ? 1 : 0,
        evaluatedAt: now,
      });
    }

    if (toRemove.length > 0)
      yield* db
        .delete(s.groupDevice)
        .where(
          and(
            eq(s.groupDevice.deviceId, deviceId),
            eq(s.groupDevice.source, "dynamic"),
            inArray(s.groupDevice.groupId, toRemove),
          ),
        );

    if (toPromote.length > 0)
      yield* db
        .update(s.groupDevice)
        .set({ source: "dynamic" })
        .where(
          and(
            eq(s.groupDevice.deviceId, deviceId),
            eq(s.groupDevice.source, "nested"),
            inArray(s.groupDevice.groupId, toPromote),
          ),
        );

    if (toAdd.length > 0)
      yield* db
        .insert(s.groupDevice)
        .ignore()
        .values(toAdd.map((groupId) => ({ groupId, deviceId, source: "dynamic" as const })));

    // Only a membership change, or an evaluation older than the throttle
    // window, makes a device check-in a write against the tenant's shared
    // group rows. The device row already records liveness; stamping every
    // evaluated group turned unrelated polling into contention on the same
    // rows, while never stamping left the user-facing timestamp stale.
    const changedGroups = [...new Set([...toAdd, ...toPromote, ...toRemove])];
    const changed = new Set(changedGroups);

    // Only groups the loop actually evaluated produce a result. A group with
    // unreadable rules was skipped before evaluation, so stamping it would
    // hide the rule problem behind a fresh "Evaluated ..." timestamp.
    const evaluatedGroups = new Set(results.map((result) => result.groupId));

    const stampedGroups = scheduled
      .filter((group) => {
        if (!evaluatedGroups.has(group.id)) return false;

        if (changed.has(group.id)) return true;

        const evaluatedAt = group.lastEvaluatedAt;

        return (
          evaluatedAt == null ||
          now.getTime() - evaluatedAt.getTime() >= DYNAMIC_GROUP_EVALUATED_THROTTLE_MS
        );
      })
      .map((group) => group.id);

    if (stampedGroups.length > 0)
      yield* db
        .update(s.enterpriseGroup)
        .set({ lastEvaluatedAt: now })
        .where(
          and(
            eq(s.enterpriseGroup.organizationId, organizationId),
            inArray(s.enterpriseGroup.id, stampedGroups),
          ),
        );

    // Only the groups whose rows changed can move a parent's union. Refreshing
    // the ancestors of each keeps nested membership correct without a full
    // tenant recompute on every device check-in.
    for (const groupId of changedGroups) yield* syncGroupInheritance(db, organizationId, groupId);

    return results;
  });

export type DynamicGroupPreviewReference = {
  readonly id: string;
  readonly name: string;
  /** Current materialised member count of the referenced group. */
  readonly count: number;
  readonly problem: string | null;
};

export type DynamicGroupPreview = {
  readonly groupId: string;
  readonly kind: "manual" | "dynamic" | "directory";
  readonly count: number;
  readonly devices: ReadonlyArray<{ id: string; name: string }>;
  readonly evaluatedAt: Date;
  /** Why this group was skipped (cycle or missing reference), or null. */
  readonly problem?: string | null;
  /** Groups named by the rules, with their current membership. */
  readonly references?: ReadonlyArray<DynamicGroupPreviewReference>;
};

/**
 * Read-only preview. Dynamic groups evaluate the current rule set live (so the
 * dashboard can show a count before saving); manual groups report the devices
 * currently linked to them.
 */
export const previewDynamicGroup = (
  db: DynamicGroupDb,
  organizationId: string,
  groupId: string,
  options: DynamicGroupSyncOptions = {},
) =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();

    const [group] = yield* db
      .select()
      .from(s.enterpriseGroup)
      .where(
        and(
          eq(s.enterpriseGroup.id, groupId),
          eq(s.enterpriseGroup.organizationId, organizationId),
        ),
      )
      .limit(1);

    if (!group) return null;

    const devices = yield* loadTenantDevices(db, organizationId);
    const endpointProtectionRequired = yield* endpointProtectionRequiredFor(db, organizationId);

    if (group.kind !== "dynamic" || group.directoryGroupId) {
      const links = yield* db
        .select()
        .from(s.groupDevice)
        .where(eq(s.groupDevice.groupId, groupId));

      const memberIds = new Set(links.map((link) => link.deviceId));

      const members = devices
        .filter((device) => memberIds.has(device.id))
        .map((device) => ({ id: device.id, name: device.name }))
        .sort((left, right) => left.name.localeCompare(right.name));

      // A linked group's members are materialised from directory membership;
      // the UI treats this as read-only rather than as an empty manual group.
      return {
        groupId,
        kind: group.directoryGroupId ? ("directory" as const) : ("manual" as const),
        count: members.length,
        devices: members,
        evaluatedAt: now,
        references: [],
      };
    }

    const rules = group.rules;

    if (!rules || rules.version !== 1)
      return {
        groupId,
        kind: "dynamic",
        count: 0,
        devices: [],
        evaluatedAt: now,
        references: [],
      };

    if (hasDynamicGroupConditions(rules) && dynamicGroupRulesProblem(rules) !== null)
      return {
        groupId,
        kind: "dynamic",
        count: 0,
        devices: [],
        evaluatedAt: now,
        references: [],
      };

    const referenceIds = dynamicGroupRuleGroupIds(rules);
    const plan = options.plan ?? (yield* loadDependencyPlan(db, organizationId));
    const referenceGroups = referenceIds.length
      ? yield* db
          .select({ id: s.enterpriseGroup.id, name: s.enterpriseGroup.name })
          .from(s.enterpriseGroup)
          .where(
            and(
              eq(s.enterpriseGroup.organizationId, organizationId),
              inArray(s.enterpriseGroup.id, [...referenceIds]),
            ),
          )
      : [];
    const groupMembership = yield* loadGroupMemberships(db, organizationId, referenceIds);
    const referenceRows: DynamicGroupPreviewReference[] = referenceIds.map((id) => {
      const referenced = referenceGroups.find((row) => row.id === id);
      const problem = plan.problems.get(id);

      return {
        id,
        name: referenced?.name ?? "Missing group",
        count: groupMembership.get(id)?.members.size ?? 0,
        problem:
          problem?.message ?? (referenced ? null : "This group does not exist in the tenant."),
      };
    });

    // A circular or missing reference means the preview cannot answer which
    // devices match. Explain it rather than showing a misleading zero.
    const previewProblem = plan.problems.get(groupId);

    if (previewProblem)
      return {
        groupId,
        kind: "dynamic",
        count: 0,
        devices: [],
        evaluatedAt: now,
        problem: previewProblem.message,
        references: referenceRows,
      };

    const declarations = yield* loadDeclarations(
      db,
      devices.map((device) => device.id),
    );

    const declarationsFor = declarationsByDevice(declarations);

    const applicationRows = yield* loadApplications(
      db,
      organizationId,
      devices.map((device) => device.id),
    );

    const userRows = yield* loadDeviceUsers(
      db,
      organizationId,
      devices.map((device) => device.id),
    );

    const excluded = yield* loadDeviceExclusions(db, groupId);
    const excludedUsers = yield* loadUserExclusions(db, groupId);

    const applications = applicationsByDevice(applicationRows);
    const users = usersByDevice(userRows);
    const catalogueStates = deviceQueryNeedsCatalogueReleases(rules)
      ? (options.catalogueReleases ??
        (yield* loadCatalogueReleaseStates(db, { organizationId, now })))
      : [];
    const catalogueReleases = catalogueReleasesByDevice(catalogueStates);
    const patchStates = deviceQueryNeedsPatchStates(rules)
      ? (options.patchStates ??
        (yield* loadPatchDeviceStates(db, organizationId, {
          deviceIds: devices.map((device) => device.id),
        })))
      : [];
    const patchReleases = patchStatesByDevice(patchStates);
    const matched: Array<{ id: string; name: string }> = [];

    for (const device of devices) {
      if (excluded.has(device.id)) continue;

      const health = healthForDevice(
        device,
        declarationsFor.get(device.id) ?? [],
        now,
        options.staleAfterDays,
        endpointProtectionRequired,
      );

      if (
        evaluateDynamicGroupRules(
          rules,
          deviceSnapshot(
            device,
            health,
            applications.get(device.id) ?? [],
            withoutExcludedUsers(users.get(device.id) ?? [], excludedUsers),
            catalogueReleases.get(device.id) ?? [],
            patchReleases.get(device.id) ?? [],
          ),
          { now, deviceId: device.id, groupMembership },
        )
      )
        matched.push({ id: device.id, name: device.name });
    }

    matched.sort((left, right) => left.name.localeCompare(right.name));

    return {
      groupId,
      kind: "dynamic",
      count: matched.length,
      devices: matched,
      evaluatedAt: now,
      problem: null,
      references: referenceRows,
    };
  });
