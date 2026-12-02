import { Effect } from "effect";
import { and, eq, inArray, isNull, or } from "drizzle-orm";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { syncDirectory } from "@mattrax/directory-sync";
import type { DirectoryProviderDefinition, DirectoryUserDirectory } from "@mattrax/directory-sync";
import type { AsmDirectoryUser, AsmRosterMapping } from "@mattrax/apple-business-manager";

/**
 * Apply an ASM roster to the tenant directory.
 *
 * ASM shares the directory pipeline with Entra and Google, but it is the
 * lowest-precedence source:
 *
 * - a person owned by Entra, SCIM, Google or manual remains that provider's
 *   row; ASM only adds class membership through the member's address;
 * - classes become directory groups and their instructor/student ids become
 *   group memberships;
 * - Apple's listing is authoritative for ASM-owned state: ASM memberships and
 *   people are removed when they disappear, while a class group row and its
 *   non-ASM members survive. Device links and policy targets keep a person.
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
 * - a live class keeps its group row and every member owned by another
 *   provider, but ASM-owned memberships that Apple no longer lists are removed;
 * - a class that vanished keeps its group row and every membership belonging
 *   to a person another provider owns. Only memberships of ASM-owned people
 *   are deleted. A later roster run that lists the class again restores them.
 *
 * The person disable re-reads `source` before writing, so a concurrent SCIM
 * adoption cannot be disabled by a stale ASM listing.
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
      .select({
        id: schema.user.id,
        externalId: schema.user.externalId,
        disabled: schema.user.disabled,
      })
      .from(schema.user)
      .where(and(eq(schema.user.organizationId, organizationId), eq(schema.user.source, "asm")));

    // Only an enabled person can transition to disabled. Re-counting an
    // already-disabled stale row on every roster run made changedUsers lie.
    const staleUsers = asmUsers.filter(
      (user) => !user.disabled && (!user.externalId || !seenUsers.has(user.externalId)),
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
        // Re-check ownership at write time: SCIM may have adopted the row
        // after the initial read. The UPDATE never disables a row another
        // source now owns.
        yield* db
          .update(schema.user)
          .set({ disabled: true, updatedAt: new Date() })
          .where(
            and(
              eq(schema.user.organizationId, organizationId),
              inArray(schema.user.id, removable),
              eq(schema.user.source, "asm"),
            ),
          );

        const stillAsm = yield* db
          .select({ id: schema.user.id })
          .from(schema.user)
          .where(
            and(
              eq(schema.user.organizationId, organizationId),
              inArray(schema.user.id, removable),
              eq(schema.user.source, "asm"),
            ),
          );

        if (stillAsm.length) {
          const stillAsmIds = stillAsm.map((user) => user.id);

          yield* db
            .delete(schema.userGroupMember)
            .where(inArray(schema.userGroupMember.userId, stillAsmIds));
          changed += stillAsmIds.length;
        }
      }
    }

    const emailByExternalId = new Map(
      mapping.users.map((user) => [user.externalId, user.email] as const),
    );
    const classesByExternalId = new Map(
      mapping.classes.map((klass) => [klass.externalId, klass] as const),
    );

    const asmGroups = yield* db
      .select({ id: schema.userGroup.id, externalId: schema.userGroup.externalId })
      .from(schema.userGroup)
      .where(
        and(
          eq(schema.userGroup.organizationId, organizationId),
          eq(schema.userGroup.source, "asm"),
        ),
      );

    if (asmGroups.length) {
      const memberships = yield* db
        .select({
          groupId: schema.userGroupMember.groupId,
          userId: schema.userGroupMember.userId,
        })
        .from(schema.userGroupMember)
        .where(
          inArray(
            schema.userGroupMember.groupId,
            asmGroups.map((group) => group.id),
          ),
        );

      if (memberships.length) {
        const memberIds = [...new Set(memberships.map((member) => member.userId))];
        const members = yield* db
          .select({
            id: schema.user.id,
            email: schema.user.email,
            externalId: schema.user.externalId,
            source: schema.user.source,
          })
          .from(schema.user)
          .where(inArray(schema.user.id, memberIds));
        const memberById = new Map(members.map((member) => [member.id, member] as const));

        // Resolve every ASM-owned person the roster still lists, so a live
        // class can distinguish a departed ASM member from a non-ASM member
        // that must be kept.
        const desiredExternalIds = [
          ...new Set(
            mapping.classes.flatMap((klass) => [...klass.membershipExternalIds]),
          ),
        ];
        const desiredEmails = [
          ...new Set(
            desiredExternalIds.flatMap((externalId) => {
              const email = emailByExternalId.get(externalId);

              return email ? [email] : [];
            }),
          ),
        ];

        const desiredAsmUsers =
          desiredExternalIds.length > 0 || desiredEmails.length > 0
            ? yield* db
                .select({
                  id: schema.user.id,
                  email: schema.user.email,
                  externalId: schema.user.externalId,
                })
                .from(schema.user)
                .where(
                  and(
                    eq(schema.user.organizationId, organizationId),
                    eq(schema.user.source, "asm"),
                    or(
                      ...(desiredExternalIds.length
                        ? [inArray(schema.user.externalId, desiredExternalIds)]
                        : []),
                      ...(desiredEmails.length
                        ? [inArray(schema.user.email, desiredEmails)]
                        : []),
                    ),
                  ),
                )
            : [];

        const desiredByExternalId = new Map(
          desiredAsmUsers.flatMap((user) =>
            user.externalId ? ([[user.externalId, user.id]] as const) : [],
          ),
        );
        const desiredByEmail = new Map(
          desiredAsmUsers.map((user) => [user.email.trim().toLowerCase(), user.id] as const),
        );

        for (const group of asmGroups) {
          const groupMembers = memberships.filter((member) => member.groupId === group.id);

          if (groupMembers.length === 0) continue;

          const klass = group.externalId ? classesByExternalId.get(group.externalId) : undefined;
          const desired = new Set<string>();

          if (klass)
            for (const externalId of klass.membershipExternalIds) {
              const email = emailByExternalId.get(externalId);
              const userId =
                desiredByExternalId.get(externalId) ??
                (email ? desiredByEmail.get(email.trim().toLowerCase()) : undefined);

              if (userId) desired.add(userId);
            }

          // A vanished class has no desired members; a live class keeps the
          // ASM members it still lists. Non-ASM memberships always survive.
          const removals = groupMembers.flatMap((member) => {
            if (memberById.get(member.userId)?.source !== "asm") return [];
            if (klass && desired.has(member.userId)) return [];

            return [member.userId];
          });

          if (removals.length) {
            yield* db
              .delete(schema.userGroupMember)
              .where(
                and(
                  eq(schema.userGroupMember.groupId, group.id),
                  inArray(schema.userGroupMember.userId, removals),
                ),
              );
            changed += removals.length;
          }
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
