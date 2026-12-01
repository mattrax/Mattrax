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
          authoritative: true,
        }),
      discoverGroups: () =>
        Effect.succeed({
          groups: mapping.classes.map((klass) => ({
            externalId: klass.externalId,
            name: klass.name,
            description: klass.description,
            members: klass.membershipExternalIds.map((externalId) => ({ externalId })),
          })),
          authoritative: true,
        }),
      resolveProfile: () => Effect.succeed(null),
      validate: () => Effect.succeed({ ok: true }),
    };

    const result = yield* syncDirectory({ db, organizationId, directory });
    const boundChannels = yield* bindAsmSharedIpadChannels(db, organizationId, mapping.users);

    return {
      users: result.users,
      classes: result.groups,
      changedUsers: result.changedUserIds.length,
      boundChannels,
    };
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
