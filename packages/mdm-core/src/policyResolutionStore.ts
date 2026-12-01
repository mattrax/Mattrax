import { Effect, Option, Schema } from "effect";
import { and, eq, inArray } from "drizzle-orm";
import { schema as s } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  containsPolicyVariables,
  OS_UPDATE_SYSTEM_POLICY_KEY,
  substitutePolicyVariables,
} from "@mattrax/enterprise-domain";
import type { PolicyVariableContext } from "@mattrax/enterprise-domain";
import { policyDataHashEffect } from "./policyHash.ts";
import { resolveEffectivePolicy } from "./policyResolution.ts";
import type {
  EffectivePolicy,
  PolicyResolutionGroup,
  PolicyResolutionUser,
  PolicyResolutionUserGroup,
} from "./policyResolution.ts";

const unique = (values: Iterable<string>) => [...new Set(values)];

/**
 * Load every assignment that can affect a device, then run the pure resolver.
 *
 * The queries are deliberately separate (rather than one join) because group
 * exclusions, direct exclusions and direct includes need to stay distinguishable
 * in the result. Tenant scoping is applied to the device by the caller and to
 * groups/policies here, so a malformed cross-tenant row cannot leak a policy.
 */
/** Substitute per-device policy variables and re-hash the resolved payload. */
const resolveConfigurationVariablesForDevice = (
  db: EnterpriseDb,
  device: { readonly id: string; readonly organizationId: string },
  configurations: ReadonlyArray<{
    readonly policyId: string;
    readonly kind: string;
    readonly data?: Schema.Json;
    readonly hash?: string;
  }>,
) =>
  Effect.gen(function* () {
    const needsVariables = configurations.some(
      (configuration) =>
        configuration.data !== undefined && containsPolicyVariables(configuration.data),
    );

    if (!needsVariables) return [...configurations];

    const [deviceRow] = yield* db
      .select({
        name: s.device.name,
        serial: s.device.serial,
        model: s.device.model,
      })
      .from(s.device)
      .where(and(eq(s.device.id, device.id), eq(s.device.organizationId, device.organizationId)))
      .limit(1);

    const [organization] = yield* db
      .select({ name: s.organization.name })
      .from(s.organization)
      .where(eq(s.organization.id, device.organizationId))
      .limit(1);

    const attributeRows = yield* db
      .select({ key: s.attributeDefinition.key, value: s.deviceAttribute.value })
      .from(s.deviceAttribute)
      .innerJoin(
        s.attributeDefinition,
        eq(s.attributeDefinition.id, s.deviceAttribute.attributeId),
      )
      .where(
        and(
          eq(s.deviceAttribute.organizationId, device.organizationId),
          eq(s.deviceAttribute.deviceId, device.id),
        ),
      );

    const variableContext: PolicyVariableContext = {
      device: deviceRow ?? null,
      tenant: organization ?? null,
      attributes: Object.fromEntries(attributeRows.map((row) => [row.key, row.value])),
    };

    return yield* Effect.forEach(configurations, (configuration) => {
      if (configuration.data === undefined || !containsPolicyVariables(configuration.data))
        return Effect.succeed(configuration);

      const data = substitutePolicyVariables(configuration.data, variableContext);

      return policyDataHashEffect(data).pipe(
        Effect.map((hash) => ({ ...configuration, data, hash })),
      );
    });
  });

export const loadPolicyResolutionInput = (
  db: EnterpriseDb,
  device: { readonly id: string; readonly organizationId: string },
): Effect.Effect<Parameters<typeof resolveEffectivePolicy>[0], unknown> =>
  Effect.gen(function* () {
    // Explicit exclusions are filtered here as well as at write time, so a row
    // that somehow survived a membership write still cannot deliver policy.
    // Group ids are resolved through the tenant so a stale edge is inert.
    const rawGroupLinks = yield* db
      .select()
      .from(s.groupDevice)
      .where(eq(s.groupDevice.deviceId, device.id));

    const exclusionRows = yield* db
      .select({ groupId: s.groupExclusion.groupId })
      .from(s.groupExclusion)
      .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupExclusion.groupId))
      .where(
        and(
          eq(s.enterpriseGroup.organizationId, device.organizationId),
          eq(s.groupExclusion.target, "device"),
          eq(s.groupExclusion.targetId, device.id),
        ),
      );

    const excludedGroupIds = new Set(exclusionRows.map((row) => row.groupId));

    const groupLinks = rawGroupLinks.filter((link) => !excludedGroupIds.has(link.groupId));

    const groupIds = unique(groupLinks.map((link) => link.groupId));

    const groupUserExclusions = groupIds.length
      ? yield* db
          .select({
            groupId: s.groupExclusion.groupId,
            userId: s.groupExclusion.targetId,
          })
          .from(s.groupExclusion)
          .where(
            and(eq(s.groupExclusion.target, "user"), inArray(s.groupExclusion.groupId, groupIds)),
          )
      : [];

    const groups: Array<PolicyResolutionGroup> = groupIds.length
      ? yield* db
          .select()
          .from(s.enterpriseGroup)
          .where(
            and(
              eq(s.enterpriseGroup.organizationId, device.organizationId),
              inArray(s.enterpriseGroup.id, groupIds),
            ),
          )
      : [];

    const groupAssignments = groupIds.length
      ? yield* db.select().from(s.groupPolicy).where(inArray(s.groupPolicy.groupId, groupIds))
      : [];

    const deviceAssignments = yield* db
      .select()
      .from(s.devicePolicy)
      .where(eq(s.devicePolicy.deviceId, device.id));

    // The default OS-update policy is a product-owned system policy. It is
    // applied to every device without an assignment row; explicit device or
    // group exclusions still win inside the resolver.
    const [implicitPolicy] = yield* db
      .select({ id: s.policy.id })
      .from(s.policy)
      .where(
        and(
          eq(s.policy.organizationId, device.organizationId),
          eq(s.policy.systemKey, OS_UPDATE_SYSTEM_POLICY_KEY),
        ),
      )
      .limit(1);

    // Linked directory users drive user-scoped policy. A disabled directory
    // user stops granting policies; directory sync disables a leaver instead of
    // deleting the row, so filtering here is what actually stops delivery. The
    // user must belong to this device's tenant.
    const users: Array<PolicyResolutionUser> = yield* db
      .select({ id: s.user.id, name: s.user.name, email: s.user.email })
      .from(s.deviceUser)
      .innerJoin(s.user, eq(s.user.id, s.deviceUser.userId))
      .where(
        and(
          eq(s.deviceUser.deviceId, device.id),
          eq(s.user.organizationId, device.organizationId),
          eq(s.user.disabled, false),
        ),
      );

    const userIds = unique(users.map((user) => user.id));

    const userGroupMembers = userIds.length
      ? yield* db
          .select({ groupId: s.userGroupMember.groupId, userId: s.userGroupMember.userId })
          .from(s.userGroupMember)
          .where(inArray(s.userGroupMember.userId, userIds))
      : [];

    const userGroupIds = unique(userGroupMembers.map((row) => row.groupId));

    const userGroups: Array<PolicyResolutionUserGroup> = userGroupIds.length
      ? yield* db
          .select({ id: s.userGroup.id, name: s.userGroup.name })
          .from(s.userGroup)
          .where(
            and(
              eq(s.userGroup.organizationId, device.organizationId),
              inArray(s.userGroup.id, userGroupIds),
            ),
          )
      : [];

    const userAssignments = userIds.length
      ? yield* db
          .select()
          .from(s.userPolicy)
          .where(
            and(
              eq(s.userPolicy.organizationId, device.organizationId),
              inArray(s.userPolicy.userId, userIds),
            ),
          )
      : [];

    const userGroupAssignments = userGroupIds.length
      ? yield* db
          .select()
          .from(s.userGroupPolicy)
          .where(
            and(
              eq(s.userGroupPolicy.organizationId, device.organizationId),
              inArray(s.userGroupPolicy.groupId, userGroupIds),
            ),
          )
      : [];

    const policyIds = unique([
      ...groupAssignments.map((assignment) => assignment.policyId),
      ...deviceAssignments.map((assignment) => assignment.policyId),
      ...userAssignments.map((assignment) => assignment.policyId),
      ...userGroupAssignments.map((assignment) => assignment.policyId),
      ...(implicitPolicy ? [implicitPolicy.id] : []),
    ]);

    const policies = policyIds.length
      ? yield* db
          .select()
          .from(s.policy)
          .where(
            and(
              eq(s.policy.organizationId, device.organizationId),
              inArray(s.policy.id, policyIds),
            ),
          )
      : [];

    const knownPolicyIds = new Set(policies.map((policy) => policy.id));

    const configurationRows = knownPolicyIds.size
      ? yield* db
          .select()
          .from(s.configuration)
          .where(inArray(s.configuration.policyId, [...knownPolicyIds]))
      : [];

    const configurations = configurationRows.flatMap((row) => {
      const data = Schema.decodeUnknownOption(Schema.Json)(row.data);

      return Option.isSome(data) ? [{ ...row, data: data.value }] : [];
    });

    const resolvedConfigurations = yield* resolveConfigurationVariablesForDevice(
      db,
      device,
      configurations,
    );

    const policyUpdatedAt = new Map(policies.map((policy) => [policy.id, policy.updatedAt]));

    return {
      deviceId: device.id,
      groups,
      groupAssignments: groupAssignments.filter((assignment) =>
        knownPolicyIds.has(assignment.policyId),
      ),
      deviceAssignments: deviceAssignments.filter((assignment) =>
        knownPolicyIds.has(assignment.policyId),
      ),
      implicitIncludes: implicitPolicy ? [implicitPolicy.id] : [],
      groupUserExclusions: groupUserExclusions.map((row) => ({
        groupId: row.groupId,
        userId: row.userId,
      })),
      users,
      userGroups,
      userGroupMembers,
      userAssignments: userAssignments.filter((assignment) =>
        knownPolicyIds.has(assignment.policyId),
      ),
      userGroupAssignments: userGroupAssignments.filter((assignment) =>
        knownPolicyIds.has(assignment.policyId),
      ),
      policies,
      configurations: resolvedConfigurations.map((configuration) => ({
        ...configuration,
        updatedAt: policyUpdatedAt.get(configuration.policyId) ?? new Date(0),
      })),
    };
  });



/**
 * Load the tenant's whole assignment graph once and resolve any device from it.
 *
 * Fleet-wide compliance cannot afford one resolution query set per device. The
 * rows are read in a fixed number of bulk queries, then each device's slice is
 * assembled in memory and passed to the same pure resolver delivery uses, so a
 * bulk answer cannot drift from a check-in.
 */
export type TenantPolicyResolutionInputs = {
  readonly devices: ReadonlyArray<{ readonly id: string }>;
  readonly inputFor: (deviceId: string) => Parameters<typeof resolveEffectivePolicy>[0] | null;
};

export const loadTenantPolicyResolutionInputs = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<TenantPolicyResolutionInputs, unknown> =>
  Effect.gen(function* () {
    const deviceRows = yield* db
      .select({ id: s.device.id })
      .from(s.device)
      .where(eq(s.device.organizationId, organizationId));
    const groupRows = yield* db
      .select({ id: s.enterpriseGroup.id, name: s.enterpriseGroup.name })
      .from(s.enterpriseGroup)
      .where(eq(s.enterpriseGroup.organizationId, organizationId));
    const userGroupRows = yield* db
      .select({ id: s.userGroup.id, name: s.userGroup.name })
      .from(s.userGroup)
      .where(eq(s.userGroup.organizationId, organizationId));
    const policyRows = yield* db
      .select()
      .from(s.policy)
      .where(eq(s.policy.organizationId, organizationId));
    const configurationRows = yield* db
      .select({
        policyId: s.configuration.policyId,
        kind: s.configuration.kind,
        scope: s.configuration.scope,
        data: s.configuration.data,
        hash: s.configuration.hash,
      })
      .from(s.configuration)
      .innerJoin(s.policy, eq(s.policy.id, s.configuration.policyId))
      .where(eq(s.policy.organizationId, organizationId));
    const groupDeviceRows = yield* db
      .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
      .from(s.groupDevice)
      .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupDevice.groupId))
      .where(eq(s.enterpriseGroup.organizationId, organizationId));
    const groupExclusionRows = yield* db
      .select({
        groupId: s.groupExclusion.groupId,
        target: s.groupExclusion.target,
        targetId: s.groupExclusion.targetId,
      })
      .from(s.groupExclusion)
      .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupExclusion.groupId))
      .where(eq(s.enterpriseGroup.organizationId, organizationId));
    const deviceAssignmentRows = yield* db
      .select({
        deviceId: s.devicePolicy.deviceId,
        policyId: s.devicePolicy.policyId,
        mode: s.devicePolicy.mode,
      })
      .from(s.devicePolicy)
      .innerJoin(s.device, eq(s.device.id, s.devicePolicy.deviceId))
      .where(eq(s.device.organizationId, organizationId));
    const userLinks = yield* db
      .select({
        deviceId: s.deviceUser.deviceId,
        userId: s.user.id,
        name: s.user.name,
        email: s.user.email,
      })
      .from(s.deviceUser)
      .innerJoin(s.user, eq(s.user.id, s.deviceUser.userId))
      .where(
        and(
          eq(s.deviceUser.organizationId, organizationId),
          eq(s.user.organizationId, organizationId),
          eq(s.user.disabled, false),
        ),
      );
    const userGroupMemberRows = yield* db
      .select({ groupId: s.userGroupMember.groupId, userId: s.userGroupMember.userId })
      .from(s.userGroupMember)
      .innerJoin(s.userGroup, eq(s.userGroup.id, s.userGroupMember.groupId))
      .where(eq(s.userGroup.organizationId, organizationId));

    const groupIds = new Set(groupRows.map((row) => row.id));
    const userGroupIds = new Set(userGroupRows.map((row) => row.id));
    const policyIds = new Set(policyRows.map((row) => row.id));

    const groupAssignmentRows = groupIds.size
      ? yield* db
          .select({
            groupId: s.groupPolicy.groupId,
            policyId: s.groupPolicy.policyId,
            mode: s.groupPolicy.mode,
          })
          .from(s.groupPolicy)
          .where(inArray(s.groupPolicy.groupId, [...groupIds]))
      : [];
    const userAssignmentRows = yield* db
      .select({
        userId: s.userPolicy.userId,
        policyId: s.userPolicy.policyId,
        mode: s.userPolicy.mode,
      })
      .from(s.userPolicy)
      .where(eq(s.userPolicy.organizationId, organizationId));
    const userGroupAssignmentRows = userGroupIds.size
      ? yield* db
          .select({
            groupId: s.userGroupPolicy.groupId,
            policyId: s.userGroupPolicy.policyId,
            mode: s.userGroupPolicy.mode,
          })
          .from(s.userGroupPolicy)
          .where(
            and(
              eq(s.userGroupPolicy.organizationId, organizationId),
              inArray(s.userGroupPolicy.groupId, [...userGroupIds]),
            ),
          )
      : [];

    const policyUpdatedAt = new Map(policyRows.map((policy) => [policy.id, policy.updatedAt]));
    const implicitPolicyIds = policyRows
      .filter((policy) => policy.systemKey === OS_UPDATE_SYSTEM_POLICY_KEY)
      .map((policy) => policy.id);
    const configurationRowsDecoded = configurationRows.flatMap((row) => {
      const data = Schema.decodeUnknownOption(Schema.Json)(row.data);

      return Option.isSome(data)
        ? [
            {
              ...row,
              data: data.value,
              updatedAt: policyUpdatedAt.get(row.policyId) ?? new Date(0),
            },
          ]
        : [];
    });

    const deviceExclusions = new Map<string, Set<string>>();
    const groupUserExclusions = new Map<string, Array<{ groupId: string; userId: string }>>();

    for (const row of groupExclusionRows) {
      if (row.target === "device") {
        const set = deviceExclusions.get(row.targetId) ?? new Set<string>();
        set.add(row.groupId);
        deviceExclusions.set(row.targetId, set);
        continue;
      }

      const list = groupUserExclusions.get(row.targetId) ?? [];
      list.push({ groupId: row.groupId, userId: row.targetId });
      groupUserExclusions.set(row.targetId, list);
    }

    const membershipsByDevice = new Map<string, Array<{ groupId: string; deviceId: string }>>();

    for (const row of groupDeviceRows) {
      const list = membershipsByDevice.get(row.deviceId) ?? [];
      list.push(row);
      membershipsByDevice.set(row.deviceId, list);
    }

    const assignmentsByDevice = new Map<
      string,
      Array<{ policyId: string; mode?: string | null }>
    >();

    for (const row of deviceAssignmentRows) {
      const list = assignmentsByDevice.get(row.deviceId) ?? [];
      list.push({ policyId: row.policyId, mode: row.mode });
      assignmentsByDevice.set(row.deviceId, list);
    }

    const usersByDevice = new Map<
      string,
      Array<{ id: string; name: string; email: string }>
    >();

    for (const row of userLinks) {
      const list = usersByDevice.get(row.deviceId) ?? [];
      list.push({ id: row.userId, name: row.name, email: row.email });
      usersByDevice.set(row.deviceId, list);
    }

    // Which groups each linked user belongs to; the resolver needs the rows,
    // not just the group ids.
    const groupsByUser = new Map<string, Array<{ groupId: string; userId: string }>>();

    for (const row of userGroupMemberRows) {
      const list = groupsByUser.get(row.userId) ?? [];
      list.push(row);
      groupsByUser.set(row.userId, list);
    }

    const userAssignmentsByUser = new Map<string, Array<{ userId: string; policyId: string; mode?: string | null }>>();

    for (const row of userAssignmentRows) {
      if (!policyIds.has(row.policyId)) continue;
      const list = userAssignmentsByUser.get(row.userId) ?? [];
      list.push(row);
      userAssignmentsByUser.set(row.userId, list);
    }

    const userGroupAssignmentsByGroup = new Map<
      string,
      Array<{ groupId: string; policyId: string; mode?: string | null }>
    >();

    for (const row of userGroupAssignmentRows) {
      if (!userGroupIds.has(row.groupId) || !policyIds.has(row.policyId)) continue;
      const list = userGroupAssignmentsByGroup.get(row.groupId) ?? [];
      list.push(row);
      userGroupAssignmentsByGroup.set(row.groupId, list);
    }

    const groupAssignmentsByGroup = new Map<
      string,
      Array<{ groupId: string; policyId: string; mode?: string | null }>
    >();

    for (const row of groupAssignmentRows) {
      if (!groupIds.has(row.groupId) || !policyIds.has(row.policyId)) continue;
      const list = groupAssignmentsByGroup.get(row.groupId) ?? [];
      list.push(row);
      groupAssignmentsByGroup.set(row.groupId, list);
    }

    const groupById = new Map(groupRows.map((row) => [row.id, row]));
    const userGroupById = new Map(userGroupRows.map((row) => [row.id, row]));
    const modeOf = (value: string | null | undefined): "include" | "exclude" =>
      value === "exclude" ? "exclude" : "include";

    const inputFor = (deviceId: string) => {
      const excludedGroupIds = deviceExclusions.get(deviceId) ?? new Set<string>();
      const memberships = (membershipsByDevice.get(deviceId) ?? []).filter(
        (row) => !excludedGroupIds.has(row.groupId) && groupById.has(row.groupId),
      );
      const deviceGroupIds = [...new Set(memberships.map((row) => row.groupId))];
      const users = usersByDevice.get(deviceId) ?? [];
      const userIds = new Set(users.map((user) => user.id));
      const userGroupIdsForDevice = new Set(
        users.flatMap((user) => (groupsByUser.get(user.id) ?? []).map((row) => row.groupId)),
      );

      return {
        deviceId,
        groups: deviceGroupIds.flatMap((groupId) => {
          const group = groupById.get(groupId);
          return group ? [group] : [];
        }),
        groupAssignments: deviceGroupIds.flatMap((groupId) =>
          (groupAssignmentsByGroup.get(groupId) ?? []).map((row) => ({
            groupId: row.groupId,
            policyId: row.policyId,
            mode: modeOf(row.mode),
          })),
        ),
        deviceAssignments: (assignmentsByDevice.get(deviceId) ?? []).map((row) => ({
          policyId: row.policyId,
          mode: modeOf(row.mode),
        })),
        implicitIncludes: implicitPolicyIds,
        groupUserExclusions: users
          .flatMap((user) => groupUserExclusions.get(user.id) ?? [])
          .filter((row) => deviceGroupIds.includes(row.groupId)),
        users,
        userGroups: [...userGroupIdsForDevice].flatMap((groupId) => {
          const group = userGroupById.get(groupId);
          return group ? [group] : [];
        }),
        userGroupMembers: readingsForUsers(userIds, groupsByUser),
        userAssignments: users.flatMap((user) =>
          (userAssignmentsByUser.get(user.id) ?? []).map((row) => ({
            userId: row.userId,
            policyId: row.policyId,
            mode: modeOf(row.mode),
          })),
        ),
        userGroupAssignments: [...userGroupIdsForDevice].flatMap((groupId) =>
          (userGroupAssignmentsByGroup.get(groupId) ?? []).map((row) => ({
            groupId: row.groupId,
            policyId: row.policyId,
            mode: modeOf(row.mode),
          })),
        ),
        policies: policyRows,
        configurations: configurationRowsDecoded,
      } satisfies Parameters<typeof resolveEffectivePolicy>[0];
    };

    return {
      devices: deviceRows,
      inputFor,
    };
  });

/** Expand the per-user group index into the resolver's member rows. */
const readingsForUsers = (
  userIds: ReadonlySet<string>,
  groupsByUser: ReadonlyMap<string, ReadonlyArray<{ groupId: string; userId: string }>>,
) =>
  [...userIds].flatMap((userId) =>
    (groupsByUser.get(userId) ?? []).map((row) => ({ groupId: row.groupId, userId })),
  );

/**
 * The device channel: device-scoped configurations, applied to every user.

 * `includeUserScoped` is for platforms with no per-login channel (Windows). It
 * adds user-scoped configurations to the device check-in, where they apply to
 * every user. Apple never sets it: user scope belongs on the user channel.
 */
export const resolveEffectivePolicyForDevice = (
  db: EnterpriseDb,
  device: { readonly id: string; readonly organizationId: string },
  options: { readonly includeUserScoped?: boolean } = {},
): Effect.Effect<EffectivePolicy, unknown> =>
  loadPolicyResolutionInput(db, device).pipe(
    Effect.map((input) =>
      resolveEffectivePolicy({
        ...input,
        ...(options.includeUserScoped ? { includeUserScoped: true } : {}),
      }),
    ),
  );

/**
 * One authenticated user channel: user-scoped configurations only.
 *
 * Device and group assignments contribute their user-scoped configurations to
 * every user; `userId` contributes its direct and directory-group assignments.
 * Device scope still beats user scope when both provide the same kind.
 */
export const resolveEffectivePolicyForUser = (
  db: EnterpriseDb,
  device: { readonly id: string; readonly organizationId: string },
  userId: string,
): Effect.Effect<EffectivePolicy, unknown> =>
  loadPolicyResolutionInput(db, device).pipe(
    Effect.flatMap((input) =>
      Effect.gen(function* () {
        const empty = (): EffectivePolicy => ({
          deviceId: device.id,
          channel: "user",
          userId,
          configurations: [],
          policies: [],
          overridden: [],
          exclusions: [],
        });

        // A bound Apple user channel is proof the person is using the device,
        // even when no administrator linked them through `device_user`. The
        // scope view already treats the bound channel as the link, so delivery
        // must too or the two disagree.
        if ((input.users ?? []).some((user) => user.id === userId))
          return resolveEffectivePolicy({ ...input, channel: "user", forUserId: userId });

        const [user] = yield* db
          .select({ id: s.user.id, name: s.user.name, email: s.user.email })
          .from(s.user)
          .where(
            and(
              eq(s.user.id, userId),
              eq(s.user.organizationId, device.organizationId),
              eq(s.user.disabled, false),
            ),
          )
          .limit(1);

        // An unbound channel, a user from another tenant, or a directory
        // leaver receives no user policy. Returning an empty set (rather than
        // the device/group user-scoped defaults) makes the check-in clear
        // anything the channel previously installed.
        if (!user) return empty();

        const members = yield* db
          .select({ groupId: s.userGroupMember.groupId, userId: s.userGroupMember.userId })
          .from(s.userGroupMember)
          .where(eq(s.userGroupMember.userId, userId));
        const groupIds = [...new Set(members.map((row) => row.groupId))];

        const groups = groupIds.length
          ? yield* db
              .select({ id: s.userGroup.id, name: s.userGroup.name })
              .from(s.userGroup)
              .where(
                and(
                  eq(s.userGroup.organizationId, device.organizationId),
                  inArray(s.userGroup.id, groupIds),
                ),
              )
          : [];
        const assignments = yield* db
          .select()
          .from(s.userPolicy)
          .where(
            and(
              eq(s.userPolicy.organizationId, device.organizationId),
              eq(s.userPolicy.userId, userId),
            ),
          );
        const groupAssignments = groupIds.length
          ? yield* db
              .select()
              .from(s.userGroupPolicy)
              .where(
                and(
                  eq(s.userGroupPolicy.organizationId, device.organizationId),
                  inArray(s.userGroupPolicy.groupId, groupIds),
                ),
              )
          : [];

        // The base loader only reads policies reachable from `device_user`.
        // This user was not in that set, so load the settings their own
        // assignments reference; otherwise the resolver drops them for lack
        // of a policy row.
        const knownPolicyIds = new Set(input.policies.map((policy) => policy.id));
        const extraPolicyIds = [
          ...new Set(
            [...assignments, ...groupAssignments].flatMap((row) =>
              knownPolicyIds.has(row.policyId) ? [] : [row.policyId],
            ),
          ),
        ];
        const extraPolicies = extraPolicyIds.length
          ? yield* db
              .select()
              .from(s.policy)
              .where(
                and(
                  eq(s.policy.organizationId, device.organizationId),
                  inArray(s.policy.id, extraPolicyIds),
                ),
              )
          : [];
        const tenantExtraPolicyIds = extraPolicies.map((policy) => policy.id);
        const extraConfigurationRows = tenantExtraPolicyIds.length
          ? yield* db
              .select()
              .from(s.configuration)
              .where(inArray(s.configuration.policyId, tenantExtraPolicyIds))
          : [];
        const extraUpdatedAt = new Map(extraPolicies.map((policy) => [policy.id, policy.updatedAt]));
        const extraConfigurations = extraConfigurationRows.flatMap((row) => {
          const data = Schema.decodeUnknownOption(Schema.Json)(row.data);

          return Option.isSome(data)
            ? [
                {
                  ...row,
                  data: data.value,
                  updatedAt: extraUpdatedAt.get(row.policyId) ?? new Date(0),
                },
              ]
            : [];
        });

        const resolvedExtraConfigurations = yield* resolveConfigurationVariablesForDevice(
          db,
          device,
          extraConfigurations,
        );

        return resolveEffectivePolicy({
          ...input,
          channel: "user",
          forUserId: userId,
          policies: [...input.policies, ...extraPolicies],
          configurations: [...input.configurations, ...resolvedExtraConfigurations],
          users: [...(input.users ?? []), user],
          userGroups: [...(input.userGroups ?? []), ...groups],
          userGroupMembers: [...(input.userGroupMembers ?? []), ...members],
          userAssignments: [
            ...(input.userAssignments ?? []),
            ...assignments.map((row) => ({
              userId: row.userId,
              policyId: row.policyId,
              mode: row.mode === "exclude" ? ("exclude" as const) : ("include" as const),
            })),
          ],
          userGroupAssignments: [
            ...(input.userGroupAssignments ?? []),
            ...groupAssignments.map((row) => ({
              groupId: row.groupId,
              policyId: row.policyId,
              mode: row.mode === "exclude" ? ("exclude" as const) : ("include" as const),
            })),
          ],
        });
      }),
    ),
  );
