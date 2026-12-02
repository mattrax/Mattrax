import { Effect } from "effect";
import { and, eq, inArray, isNull } from "drizzle-orm";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { syncDirectory } from "@mattrax/directory-sync";
import type { DirectoryProviderDefinition, DirectoryUserDirectory } from "@mattrax/directory-sync";
import type { AsmDirectoryUser, AsmRosterMapping } from "@mattrax/apple-business-manager";

/**
 * Apply an ASM roster to the tenant directory.
 *
 * ASM shares the directory pipeline with Entra and Google, so import,
 * deduplication, leaver handling and group membership all behave the same:
 *
 * - a person already owned by another directory provider is never rewritten;
 *   the ASM record is a duplicate and is skipped;
 * - a manual or SCIM person with the same address is adopted and attributed to
 *   ASM (the shared pipeline's existing rule);
 * - classes become directory groups and their instructor/student ids become
 *   group memberships;
 * - Apple's listing is authoritative, so people and classes Apple no longer
 *   returns are disabled/removed without touching device links.
 */
const ASM_DIRECTORY_PROVIDER: DirectoryProviderDefinition = {
  id: "asm",
  label: "Apple School Manager",
  shortLabel: "ASM",
  capabilities: {
    users: true,
    groups: true,
    ssoSignIn: false,
    deepLink: false,
    incremental: false,
  },
  userSource: "asm",
  groupSource: "asm",
  adminDirectoryUrl: "https://school.apple.com",
  credentials: "tenant",
  deepLink: () => null,
};

export type AsmRosterApplyResult = {
  readonly users: number;
  readonly classes: number;
  readonly changedUsers: number;
  readonly boundChannels: number;
};

export const applyAsmRoster = (
  db: EnterpriseDb,
  organizationId: string,
  mapping: AsmRosterMapping,
): Effect.Effect<AsmRosterApplyResult, unknown> =>
  Effect.gen(function* () {
    const emailByExternalId = new Map(
      mapping.users.map((user) => [user.externalId, user.email] as const),
    );

    const directory: DirectoryUserDirectory<never> = {
      provider: ASM_DIRECTORY_PROVIDER,
      discoverUsers: () =>
        Effect.succeed({
          users: mapping.users.map((user) => ({
            externalId: user.externalId,
            email: user.email,
            name: user.name,
            disabled: false,
            orgUnit: user.roles.length ? user.roles.join(", ") : undefined,
          })),
          // Removal is reconciled below, where a person still linked to a
          // device or policy can be kept even though Apple no longer lists
          // them.
          authoritative: false,
        }),
      discoverGroups: () =>
        Effect.succeed({
          groups: mapping.classes.map((klass) => ({
            externalId: klass.externalId,
            name: klass.name,
            description: klass.description,
            members: klass.membershipExternalIds.map((externalId) => ({
              externalId,
              // A person Entra/SCIM already owns keeps that provider's id.
              // The address lets the group phase resolve the same person and
              // add the ASM class membership without taking the row over.
              ...(emailByExternalId.get(externalId)
                ? { email: emailByExternalId.get(externalId)! }
                : {}),
            })),
          })),
          // ASM membership is additive. Classes and members that disappear
          // are reconciled below so a class group row and its non-ASM members
          // survive.
          authoritative: false,
        }),
      resolveProfile: () => Effect.succeed(null),
      validate: () => Effect.succeed({ ok: true }),
    };

    const result = yield* syncDirectory({ db, organizationId, directory });
    const reconciled = yield* reconcileAsmRosterRemovals(db, organizationId, mapping);
    const boundChannels = yield* bindAsmSharedIpadChannels(db, organizationId, mapping.users);

    return {
      users: result.users,
      classes: result.groups,
      changedUsers: result.changedUserIds.length + reconciled,
      boundChannels,
    };
  });

/**
 * Retire ASM directory state that the latest full listing no longer contains.
 *
 * Apple's Roster API returns the complete roster, but it is not the only owner
 * of a person or a class: Entra/SCIM win a shared person, and a device link or
 * an explicit policy assignment means an ASM person still has a reason to
 * exist. ASM therefore removes only what it owns:
 *
 * - a person still `source = 'asm'` that vanished from the roster is disabled
 *   when nothing links them to a device or policy, and kept intact otherwise;
 * - a class that vanished keeps its group row and every membership belonging
 *   to a person another provider owns. Only memberships of ASM-owned people
 *   are deleted. A later roster run that lists the class again restores them.
 *
 * Counting the state that changed lets the caller wake the same devices a
 * directory delivery would.
 */
const reconcileAsmRosterRemovals = (
  db: EnterpriseDb,
  organizationId: string,
  mapping: AsmRosterMapping,
): Effect.Effect<number, unknown> =>
  Effect.gen(function* () {
    let changed = 0;

    const seenUsers = new Set(mapping.users.map((user) => user.externalId));
    const asmUsers = yield* db
      .select({ id: schema.user.id, externalId: schema.user.externalId })
      .from(schema.user)
      .where(
        and(eq(schema.user.organizationId, organizationId), eq(schema.user.source, "asm")),
      );

    const staleUsers = asmUsers.filter(
      (user) => !user.externalId || !seenUsers.has(user.externalId),
    );

    if (staleUsers.length) {
      const ids = staleUsers.map((user) => user.id);

      // A device link or an explicit policy keeps the person even when Apple
      // stops listing them. These reads are per tenant and bounded by the
      // stale set, which is normally a handful of leavers.
      const deviceLinks = yield* db
        .select({ userId: schema.deviceUser.userId })
        .from(schema.deviceUser)
        .where(inArray(schema.deviceUser.userId, ids));
      const appleLinks = yield* db
        .select({ userId: schema.deviceAppleUser.directoryUserId })
        .from(schema.deviceAppleUser)
        .where(inArray(schema.deviceAppleUser.directoryUserId, ids));
      const byodLinks = yield* db
        .select({ userId: schema.appleByodEnrollment.directoryUserId })
        .from(schema.appleByodEnrollment)
        .where(inArray(schema.appleByodEnrollment.directoryUserId, ids));
      const policyLinks = yield* db
        .select({ userId: schema.userPolicy.userId })
        .from(schema.userPolicy)
        .where(inArray(schema.userPolicy.userId, ids));
      const licenceLinks = yield* db
        .select({ userId: schema.userVppAssignment.userId })
        .from(schema.userVppAssignment)
        .where(inArray(schema.userVppAssignment.userId, ids));

      const owned = new Set<string>();
      for (const row of [...deviceLinks, ...appleLinks, ...byodLinks, ...policyLinks, ...licenceLinks])
        if (row.userId) owned.add(row.userId);

      const removable = ids.filter((id) => !owned.has(id));

      if (removable.length) {
        yield* db
          .update(schema.user)
          .set({ disabled: true, updatedAt: new Date() })
          .where(
            and(
              eq(schema.user.organizationId, organizationId),
              inArray(schema.user.id, removable),
            ),
          );
        yield* db
          .delete(schema.userGroupMember)
          .where(inArray(schema.userGroupMember.userId, removable));
        changed += removable.length;
      }
    }

    const seenClasses = new Set(mapping.classes.map((klass) => klass.externalId));
    const asmGroups = yield* db
      .select({ id: schema.userGroup.id, externalId: schema.userGroup.externalId })
      .from(schema.userGroup)
      .where(
        and(
          eq(schema.userGroup.organizationId, organizationId),
          eq(schema.userGroup.source, "asm"),
        ),
      );

    const staleGroupIds = asmGroups
      .filter((group) => !group.externalId || !seenClasses.has(group.externalId))
      .map((group) => group.id);

    if (staleGroupIds.length) {
      const memberships = yield* db
        .select({
          groupId: schema.userGroupMember.groupId,
          userId: schema.userGroupMember.userId,
        })
        .from(schema.userGroupMember)
        .where(inArray(schema.userGroupMember.groupId, staleGroupIds));

      if (memberships.length) {
        const memberIds = [...new Set(memberships.map((member) => member.userId))];
        const members = yield* db
          .select({ id: schema.user.id, source: schema.user.source })
          .from(schema.user)
          .where(inArray(schema.user.id, memberIds));
        const asmMemberIds = new Set(
          members.filter((member) => member.source === "asm").map((member) => member.id),
        );

        if (asmMemberIds.size) {
          yield* db
            .delete(schema.userGroupMember)
            .where(
              and(
                inArray(schema.userGroupMember.groupId, staleGroupIds),
                inArray(schema.userGroupMember.userId, [...asmMemberIds]),
              ),
            );
          changed += asmMemberIds.size;
        }
      }
    }

    return changed;
  });

/**
 * Link Shared iPad user channels to directory people by the Managed Apple
 * Account Apple reports.
 *
 * The binding is intentionally *unverified*: a device-signed Shared iPad login
 * proves the device, not the person, so user-scoped policy keeps requiring a
 * certificate or operator-verified binding. The link still gives the dashboard
 * and audit trail a name, and a later manual confirmation can promote it
 * without re-entering the account.
 */
export const bindAsmSharedIpadChannels = (
  db: EnterpriseDb,
  organizationId: string,
  users: ReadonlyArray<AsmDirectoryUser>,
): Effect.Effect<number, unknown> =>
  Effect.gen(function* () {
    if (!users.length) return 0;

    const devices = yield* db
      .select({ id: schema.device.id })
      .from(schema.device)
      .where(eq(schema.device.organizationId, organizationId));

    if (!devices.length) return 0;

    const deviceIds = devices.map((device) => device.id);

    const channels = yield* db
      .select({
        deviceId: schema.deviceAppleUser.deviceId,
        userId: schema.deviceAppleUser.userId,
      })
      .from(schema.deviceAppleUser)
      .where(
        and(
          inArray(schema.deviceAppleUser.deviceId, deviceIds),
          isNull(schema.deviceAppleUser.directoryUserId),
          isNull(schema.deviceAppleUser.identitySource),
        ),
      );

    if (!channels.length) return 0;

    const emails = users.map((user) => user.email);
    const people = yield* db
      .select({ id: schema.user.id, email: schema.user.email })
      .from(schema.user)
      .where(
        and(
          eq(schema.user.organizationId, organizationId),
          eq(schema.user.source, "asm"),
          eq(schema.user.disabled, false),
          inArray(schema.user.email, emails),
        ),
      );

    const byEmail = new Map(people.map((person) => [person.email.trim().toLowerCase(), person.id]));

    let bound = 0;

    for (const channel of channels) {
      const email = channel.userId.trim().toLowerCase();
      const directoryUserId = byEmail.get(email);

      if (!directoryUserId) continue;

      yield* db
        .update(schema.deviceAppleUser)
        .set({
          directoryUserId,
          identitySource: "managed-apple-account",
          identityUpn: email,
          identityVerifiedAt: null,
        })
        .where(
          and(
            eq(schema.deviceAppleUser.deviceId, channel.deviceId),
            eq(schema.deviceAppleUser.userId, channel.userId),
            isNull(schema.deviceAppleUser.directoryUserId),
          ),
        );

      bound++;
    }

    return bound;
  });
