import { GroupId, UserId } from "@mattrax/crypto";
import { Data, Effect } from "effect";
import { and, eq, inArray, or, sql } from "drizzle-orm";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import type {
  DirectoryGroupMember,
  DirectoryGroupRecord,
  DirectoryProviderGroupSource,
  DirectoryProviderUserSource,
  DirectoryUserDirectory,
  DirectoryUserRecord,
} from "./provider.js";

/** Guards a runaway provider that never clears its next cursor. */
export const DIRECTORY_SYNC_MAX_PAGES = 1000;

/**
 * Rows per mirrored write. A page is diffed in memory and flushed in chunks,
 * so a large directory costs a bounded number of statements per page instead
 * of one write per user or membership.
 */
export const DIRECTORY_SYNC_CHUNK_SIZE = 200;

const chunk = <T>(values: ReadonlyArray<T>, size: number): T[][] => {
  const chunks: T[][] = [];

  for (let index = 0; index < values.length; index += size)
    chunks.push(values.slice(index, index + size));

  return chunks;
};

export type DirectorySyncDatabase = Pick<
  EnterpriseDb,
  "query" | "select" | "insert" | "update" | "delete"
>;

export class DirectorySyncError extends Data.TaggedError("DirectorySyncError")<{
  readonly message: string;
  readonly phase: "users" | "groups";
}> {}

export class DirectorySyncTransactionError extends Data.TaggedError(
  "DirectorySyncTransactionError",
)<{
  readonly phase: "users" | "groups";
  readonly cause: unknown;
}> {}

const now = () => new Date();

const normalisedEmail = (email: string) => email.trim().toLowerCase();

/**
 * Which provider owns a directory person when more than one describes them.
 *
 * Higher wins. Entra is the tenant's identity system, SCIM is an explicit
 * provisioning contract, Google is a full directory, a manually created person
 * is an administrator decision, and ASM is a roster that only knows the people
 * in Apple's classes. A lower-precedence provider never rewrites a row owned
 * by a higher one; it can still add class membership through
 * `DirectoryGroupMember.email`.
 */
export const DIRECTORY_SOURCE_PRECEDENCE = {
  entra: 5,
  scim: 4,
  google: 3,
  manual: 2,
  asm: 1,
} as const;

export const directorySourcePrecedence = (source: string): number =>
  DIRECTORY_SOURCE_PRECEDENCE[source as keyof typeof DIRECTORY_SOURCE_PRECEDENCE] ?? 0;

/**
 * Collapse duplicate people within one provider page.
 *
 * A provider may repeat an object inside a batch (or across a page boundary
 * that the caller joined). The page is diffed and written as one set, so a
 * duplicate has to merge here: two inserts for one provider id would fail the
 * unique key.
 *
 * The later record wins for the fields it supplies. An address contested by a
 * different identity is not taken over: the first identity on the page keeps
 * the address, the other record is dropped from the write set, and its
 * provider id is reported so the authoritative pass still treats it as seen
 * (a person the provider listed must never be disabled merely because their
 * address collided with another record on the page).
 */
const dedupeUserPage = (
  page: ReadonlyArray<DirectoryUserRecord>,
  droppedExternalIds: Set<string>,
): ReadonlyArray<DirectoryUserRecord> => {
  const merged: DirectoryUserRecord[] = [];
  const indexByExternalId = new Map<string, number>();
  const claimedEmails = new Set<string>();

  for (const record of page) {
    // Without a provider object id the person cannot be upserted; keep the
    // record so the rest of the page logic decides (it skips them).
    if (!record.externalId) {
      merged.push(record);
      continue;
    }

    const existingIndex = indexByExternalId.get(record.externalId);
    const incomingEmail = record.email ? normalisedEmail(record.email) : "";

    if (existingIndex !== undefined) {
      // Merge field by field so an absent field on the later record keeps the
      // value the earlier one supplied.
      const previous = merged[existingIndex]!;
      const previousEmail = previous.email ? normalisedEmail(previous.email) : "";
      const disabled = record.disabled ?? previous.disabled;
      const removed = record.removed ?? previous.removed;
      const orgUnit = record.orgUnit ?? previous.orgUnit;

      // A repeated identity cannot take an address another identity already
      // claimed on this page; it keeps the address it merged with.
      let email = record.email || previous.email;

      if (incomingEmail && incomingEmail !== previousEmail) {
        if (claimedEmails.has(incomingEmail)) {
          email = previous.email;
        } else {
          if (previousEmail) claimedEmails.delete(previousEmail);

          claimedEmails.add(incomingEmail);
        }
      }

      merged[existingIndex] = {
        externalId: record.externalId,
        email,
        name: record.name || previous.name,
        ...(disabled === undefined ? {} : { disabled }),
        ...(removed === undefined ? {} : { removed }),
        ...(orgUnit === undefined ? {} : { orgUnit }),
      };
      continue;
    }

    if (incomingEmail && claimedEmails.has(incomingEmail)) {
      droppedExternalIds.add(record.externalId);
      continue;
    }

    indexByExternalId.set(record.externalId, merged.length);

    if (incomingEmail) claimedEmails.add(incomingEmail);

    merged.push(record);
  }

  return merged;
};

/**
 * Collapse duplicate groups within one provider page, unioning their member
 * lists. A later record overrides the group's display fields and its removal
 * flag, matching the last-write-wins order the rest of the pipeline uses.
 */
const dedupeGroupPage = (
  page: ReadonlyArray<DirectoryGroupRecord>,
): ReadonlyArray<DirectoryGroupRecord> => {
  type MutableGroup = { -readonly [Key in keyof DirectoryGroupRecord]: DirectoryGroupRecord[Key] };

  const merged = new Map<string, MutableGroup>();

  for (const record of page) {
    const existing = merged.get(record.externalId);

    if (!existing) {
      merged.set(record.externalId, { ...record, members: [...record.members] });
      continue;
    }

    existing.name = record.name || existing.name;
    existing.description = record.description ?? existing.description;
    existing.removed = record.removed ?? existing.removed;
    existing.members = [...existing.members, ...record.members];
  }

  return [...merged.values()];
};

export type DirectoryUserPageContext = {
  readonly organizationId: string;
  readonly source: DirectoryProviderUserSource;
  readonly seenExternalIds: Set<string>;
  readonly changedUserIds: Set<string>;
  readonly onUser?: () => void;
  readonly at?: Date;
};

/**
 * Apply one page of users inside a transaction.
 *
 * Directory sync owns `user` rows only. It never creates dashboard accounts,
 * memberships, invitations or `ssoIdentity` links: an account is a separate
 * identity that signs in, while a directory user is a person a policy or group
 * can target. Removing a person from the directory therefore disables them and
 * drops their directory memberships but leaves device links intact so the
 * dashboard can still explain what the device was.
 */
export const applyUserPage = (
  database: DirectorySyncDatabase,
  page: ReadonlyArray<DirectoryUserRecord>,
  context: DirectoryUserPageContext,
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    const { organizationId, source, seenExternalIds } = context;
    const timestamp = context.at ?? now();
    // Records dropped from the write set because another identity claimed
    // their address still belong to this authoritative listing.
    const droppedExternalIds = new Set<string>();
    const records = dedupeUserPage(page, droppedExternalIds);

    // Load everything this page may touch once, then diff in memory. A page of
    // a thousand people is three reads and a handful of chunked writes instead
    // of one or two queries per row.
    const externalIds = [
      ...new Set(records.flatMap((user) => (user.externalId ? [user.externalId] : []))),
    ];

    const emails = [
      ...new Set(
        records.flatMap((user) => {
          const email = user.email ? normalisedEmail(user.email) : "";

          return email ? [email] : [];
        }),
      ),
    ];

    const scope = [
      externalIds.length ? inArray(schema.user.externalId, externalIds) : undefined,
      emails.length ? inArray(schema.user.email, emails) : undefined,
    ].filter((condition): condition is NonNullable<typeof condition> => Boolean(condition));

    const existingRows = scope.length
      ? yield* database
          .select()
          .from(schema.user)
          .where(and(eq(schema.user.organizationId, organizationId), or(...scope)))
      : [];

    const byExternalId = new Map(
      existingRows.flatMap((row) => (row.externalId ? ([[row.externalId, row]] as const) : [])),
    );
    const byEmail = new Map(existingRows.map((row) => [row.email, row]));

    type UserInsert = typeof schema.user.$inferInsert;

    const inserts: UserInsert[] = [];
    const updates: UserInsert[] = [];
    /**
     * Rows whose provider object id or address changed.
     *
     * Those columns are unique per tenant and cannot ride the bulk upsert:
     * MySQL checks every unique key on an upsert, so two people exchanging
     * addresses could make it update each other's row. Applying them by id
     * keeps an ordinary address change exact; a true swap still fails loudly
     * on the unique key instead of silently corrupting a person.
     */
    const identityUpdates: UserInsert[] = [];
    const disabledIds: string[] = [];
    const disabledExistingIds: string[] = [];

    for (const user of records) {
      const email = user.email ? normalisedEmail(user.email) : "";

      // Match the provider object first, then the tenant-local address. Both
      // lookups stayed inside this organization's page read: another tenant's
      // directory and the global account table are never consulted.
      let existing = user.externalId ? byExternalId.get(user.externalId) : undefined;

      // An address already owned by a different directory provider is only
      // adopted when this provider ranks higher. The row then moves to the new
      // owner (name, address and provider id), which is what makes "run ASM
      // first, then Entra" converge to the same person as the reverse order.
      // A lower-precedence provider leaves the row untouched: ASM can add
      // class membership, but never takes ownership of an Entra/SCIM/Google or
      // manual person.
      let ownedByOtherProvider = false;

      if (!existing && email) {
        const byAddress = byEmail.get(email);

        if (byAddress) {
          const incoming = directorySourcePrecedence(source);
          const current = directorySourcePrecedence(byAddress.source);

          if (byAddress.source === source || incoming > current) existing = byAddress;
          else ownedByOtherProvider = true;
        }
      }

      if (ownedByOtherProvider) continue;

      if (user.removed || user.disabled) {
        // Disabled/deleted records still belong to this authoritative listing.
        // Seeing them prevents the final reconciliation pass from treating
        // them as missing on every full sync.
        seenExternalIds.add(user.externalId);

        if (existing) {
          if (!existing.disabled) {
            disabledIds.push(existing.id);
            disabledExistingIds.push(existing.id);
          } else {
            disabledExistingIds.push(existing.id);
          }
        }

        continue;
      }

      // A directory person needs an object id and an address; without either
      // there is nothing stable to upsert.
      if (!email || !user.externalId) continue;

      seenExternalIds.add(user.externalId);

      const name = user.name?.trim() || email;

      if (!existing) {
        const id = UserId.make();

        inserts.push({
          id,
          organizationId,
          name,
          email,
          externalId: user.externalId,
          source,
          disabled: false,
          createdAt: timestamp,
          updatedAt: timestamp,
        });
        // A new person is a change the caller must be able to wake for, the
        // same way a membership change is.
        context.changedUserIds.add(id);
      } else {
        // Only write when something changed. Google has no delta cursor, so a
        // full sync runs every time; bumping `updatedAt` on every row would
        // churn the dashboard and destroy "changed since" signals.
        const changed =
          existing.name !== name ||
          existing.email !== email ||
          existing.externalId !== user.externalId ||
          existing.source !== source ||
          existing.disabled;

        const identityChanged = existing.email !== email || existing.externalId !== user.externalId;

        if (changed)
          (identityChanged ? identityUpdates : updates).push({
            id: existing.id,
            organizationId,
            name,
            email,
            externalId: user.externalId,
            source,
            disabled: false,
            createdAt: existing.createdAt,
            updatedAt: timestamp,
          });

        // Re-enabling a person is a state change devices must observe; other
        // field updates are not.
        if (existing.disabled) context.changedUserIds.add(existing.id);
      }

      context.onUser?.();
    }

    for (const externalId of droppedExternalIds) seenExternalIds.add(externalId);

    for (const batch of chunk(inserts, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database.insert(schema.user).values(batch);

    // A upsert keyed by id applies each row's own values in one statement per
    // chunk; the NOT NULL columns are all present because the update carries
    // the existing row's createdAt. Uniquely indexed columns stay out of the
    // statement and are applied below.
    for (const batch of chunk(updates, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database
        .insert(schema.user)
        .values(batch)
        .onDuplicateKeyUpdate({
          set: {
            name: sql`values(${schema.user.name})`,
            source: sql`values(${schema.user.source})`,
            disabled: sql`values(${schema.user.disabled})`,
            updatedAt: sql`values(${schema.user.updatedAt})`,
          },
        });

    // A changed address or provider id cannot ride the upsert: MySQL checks
    // every unique key on the incoming row, and two people swapping addresses
    // could otherwise update each other's row. These are rare enough to apply
    // one at a time, still inside the page transaction; an actual swap fails
    // on the unique key rather than corrupting either person.
    for (const identity of identityUpdates)
      yield* database
        .update(schema.user)
        .set({
          name: identity.name,
          email: identity.email,
          externalId: identity.externalId,
          source: identity.source,
          disabled: identity.disabled,
          updatedAt: identity.updatedAt,
        })
        .where(eq(schema.user.id, identity.id));

    for (const batch of chunk(disabledIds, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database
        .update(schema.user)
        .set({ disabled: true, updatedAt: timestamp })
        .where(and(eq(schema.user.organizationId, organizationId), inArray(schema.user.id, batch)));

    // The person's directory grants go with them. Accounts, memberships and
    // SSO identity links are not directory state and are untouched, but every
    // disabled person on the page shares one membership read and one delete
    // per chunk of people. A directory person belongs to one tenant and
    // membership rows key on their id, so no tenant-wide group list is needed
    // to scope the delete.
    for (const batch of chunk(disabledExistingIds, DIRECTORY_SYNC_CHUNK_SIZE)) {
      const memberships = yield* database
        .select({ userId: schema.userGroupMember.userId })
        .from(schema.userGroupMember)
        .where(inArray(schema.userGroupMember.userId, batch));

      const members = new Set(memberships.map((membership) => membership.userId));

      if (members.size === 0) continue;

      yield* database
        .delete(schema.userGroupMember)
        .where(inArray(schema.userGroupMember.userId, batch));

      // Wake devices only for an actual enabled-state or membership
      // transition, not because the same disabled record appeared again.
      for (const userId of members) context.changedUserIds.add(userId);
    }

    for (const userId of disabledIds) context.changedUserIds.add(userId);
  });

export type DirectoryGroupPageContext = {
  readonly organizationId: string;
  readonly source: DirectoryProviderGroupSource;
  readonly seenExternalIds: Set<string>;
  readonly changedUserIds: Set<string>;
  readonly onGroup?: () => void;
  readonly at?: Date;
  /** Complete provider membership listing for each group on this page. */
  readonly authoritative?: boolean;
};

/**
 * Apply one page of groups (and membership deltas) inside a transaction.
 *
 * The page's groups, their members and the current membership rows are read
 * first and diffed in memory, so the work scales with the page rather than
 * with each group's member list.
 */
export const applyGroupPage = (
  database: DirectorySyncDatabase,
  page: ReadonlyArray<DirectoryGroupRecord>,
  context: DirectoryGroupPageContext,
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    const { organizationId, source, seenExternalIds } = context;
    const timestamp = context.at ?? now();
    const records = dedupeGroupPage(page);

    const externalIds = [...new Set(records.map((group) => group.externalId))];

    const existingGroups = externalIds.length
      ? yield* database
          .select()
          .from(schema.userGroup)
          .where(
            and(
              eq(schema.userGroup.organizationId, organizationId),
              inArray(schema.userGroup.externalId, externalIds),
            ),
          )
      : [];

    const groupsByExternalId = new Map(
      existingGroups.flatMap((group) =>
        group.externalId ? ([[group.externalId, group]] as const) : [],
      ),
    );

    // Members are matched by provider object id inside this tenant's
    // directory, or by address when the person is owned by another provider
    // that knows them under a different id. One read covers every member of
    // every group on the page.
    const memberExternalIds = [
      ...new Set(
        records.flatMap((group) =>
          group.members.flatMap((member) => (member.externalId ? [member.externalId] : [])),
        ),
      ),
    ];

    const memberEmails = [
      ...new Set(
        records.flatMap((group) =>
          group.members.flatMap((member) => {
            const email = member.email ? normalisedEmail(member.email) : "";

            return email ? [email] : [];
          }),
        ),
      ),
    ];

    const memberScope = [
      memberExternalIds.length ? inArray(schema.user.externalId, memberExternalIds) : undefined,
      memberEmails.length ? inArray(schema.user.email, memberEmails) : undefined,
    ].filter((condition): condition is NonNullable<typeof condition> => Boolean(condition));

    const memberUsers = memberScope.length
      ? yield* database
          .select({
            id: schema.user.id,
            email: schema.user.email,
            externalId: schema.user.externalId,
            disabled: schema.user.disabled,
          })
          .from(schema.user)
          .where(and(eq(schema.user.organizationId, organizationId), or(...memberScope)))
      : [];

    const usersByExternalId = new Map(
      memberUsers.flatMap((user) => (user.externalId ? ([[user.externalId, user]] as const) : [])),
    );
    const usersByEmail = new Map(
      memberUsers.map((user) => [normalisedEmail(user.email), user] as const),
    );

    const resolveMember = (member: DirectoryGroupMember) =>
      usersByExternalId.get(member.externalId) ??
      (member.email ? usersByEmail.get(normalisedEmail(member.email)) : undefined);

    const knownGroupIds = records.flatMap((group) => {
      const existing = groupsByExternalId.get(group.externalId);

      return existing ? [existing.id] : [];
    });

    const membershipRows = knownGroupIds.length
      ? yield* database
          .select({
            groupId: schema.userGroupMember.groupId,
            userId: schema.userGroupMember.userId,
          })
          .from(schema.userGroupMember)
          .where(inArray(schema.userGroupMember.groupId, knownGroupIds))
      : [];

    const membershipsByGroup = new Map<string, Set<string>>();

    for (const membership of membershipRows) {
      const members = membershipsByGroup.get(membership.groupId);

      if (members) members.add(membership.userId);
      else membershipsByGroup.set(membership.groupId, new Set([membership.userId]));
    }

    type UserGroupInsert = typeof schema.userGroup.$inferInsert;

    const groupInserts: UserGroupInsert[] = [];
    const groupUpdates: UserGroupInsert[] = [];
    const removedGroupIds: string[] = [];
    const memberInserts: Array<{ groupId: string; userId: string }> = [];
    /** Users whose membership this page adds or removes. */
    const changedMembers = new Set<string>();
    /**
     * Removals are grouped so each affected group costs one delete per chunk.
     * A set keeps a person listed for both an explicit and an authoritative
     * removal from being deleted twice.
     */
    const memberRemovals = new Map<string, Set<string>>();

    const removeMember = (groupId: string, userId: string) => {
      const removals = memberRemovals.get(groupId);

      if (removals) removals.add(userId);
      else memberRemovals.set(groupId, new Set([userId]));

      changedMembers.add(userId);
    };

    for (const group of records) {
      const existing = groupsByExternalId.get(group.externalId);

      if (group.removed) {
        if (existing) {
          // Deleting the group cascades its memberships; those users must be
          // refreshed so their devices drop the group's policies.
          for (const userId of membershipsByGroup.get(existing.id) ?? [])
            changedMembers.add(userId);

          removedGroupIds.push(existing.id);
        }

        continue;
      }

      let groupId = existing?.id;

      if (!groupId) {
        groupId = GroupId.make();
        groupInserts.push({
          id: groupId,
          organizationId,
          name: group.name || group.externalId,
          externalId: group.externalId,
          description: group.description ?? null,
          source,
          createdAt: timestamp,
          updatedAt: timestamp,
        });
      } else if (
        existing &&
        (existing.name !== (group.name || existing.name) ||
          existing.description !== (group.description ?? existing.description) ||
          existing.source !== source)
      ) {
        groupUpdates.push({
          id: groupId,
          organizationId,
          name: group.name || existing.name,
          externalId: group.externalId,
          description: group.description ?? existing.description,
          source,
          createdAt: existing.createdAt,
          updatedAt: timestamp,
        });
      }

      const existingMembers = membershipsByGroup.get(groupId) ?? new Set<string>();
      const desiredUserIds = new Set<string>();
      const explicitRemovals = new Set<string>();

      // Desired membership is computed before any removal is applied, so the
      // order of a person's entries on the page cannot change the result: an
      // add wins over a removal for the same person, which is what "the
      // provider's listing is the union of its entries" means here.
      for (const member of group.members) {
        const directoryUser = resolveMember(member);

        if (!directoryUser) continue;

        // A suspended/deleted person may still appear in an upstream group
        // listing. They must not regain directory grants after the user phase
        // disabled them.
        if (directoryUser.disabled) continue;

        if (member.removed) {
          explicitRemovals.add(directoryUser.id);
          continue;
        }

        desiredUserIds.add(directoryUser.id);
      }

      for (const userId of desiredUserIds)
        if (!existingMembers.has(userId)) {
          memberInserts.push({ groupId, userId });
          changedMembers.add(userId);
        }

      for (const userId of explicitRemovals)
        if (!desiredUserIds.has(userId) && existingMembers.has(userId))
          removeMember(groupId, userId);

      if (context.authoritative)
        for (const userId of existingMembers)
          if (!desiredUserIds.has(userId)) removeMember(groupId, userId);

      seenExternalIds.add(group.externalId);
      context.onGroup?.();
    }

    for (const batch of chunk(groupInserts, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database.insert(schema.userGroup).values(batch);

    for (const batch of chunk(groupUpdates, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database
        .insert(schema.userGroup)
        .values(batch)
        .onDuplicateKeyUpdate({
          set: {
            name: sql`values(${schema.userGroup.name})`,
            description: sql`values(${schema.userGroup.description})`,
            source: sql`values(${schema.userGroup.source})`,
            updatedAt: sql`values(${schema.userGroup.updatedAt})`,
          },
        });

    for (const batch of chunk(removedGroupIds, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database.delete(schema.userGroup).where(inArray(schema.userGroup.id, batch));

    for (const batch of chunk(memberInserts, DIRECTORY_SYNC_CHUNK_SIZE))
      yield* database.insert(schema.userGroupMember).ignore().values(batch);

    for (const [groupId, userIds] of memberRemovals)
      for (const batch of chunk([...userIds], DIRECTORY_SYNC_CHUNK_SIZE))
        yield* database
          .delete(schema.userGroupMember)
          .where(
            and(
              eq(schema.userGroupMember.groupId, groupId),
              inArray(schema.userGroupMember.userId, batch),
            ),
          );

    for (const userId of changedMembers) context.changedUserIds.add(userId);
  });

export type DirectorySyncProgress = {
  readonly users: number;
  readonly groups: number;
  /** Provider cursor persisted for the next users run, when incremental. */
  readonly usersDelta?: string;
  readonly groupsDelta?: string;
};

export type DirectorySyncOptions<E = unknown> = {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly directory: DirectoryUserDirectory<E>;
  readonly usersCursor?: string | null;
  readonly groupsCursor?: string | null;
  readonly syncUsersAndGroups?: boolean;
  readonly at?: Date;
  /**
   * Runs in the same transaction as final authoritative reconciliation, so a
   * cursor can never be persisted past work that rolled back.
   */
  readonly onUsersComplete?: (
    progress: {
      readonly users: number;
      readonly groups: number;
      readonly cursor?: string;
    },
    database: DirectorySyncDatabase,
  ) => Effect.Effect<void, unknown>;
  readonly onGroupsComplete?: (
    progress: {
      readonly users: number;
      readonly groups: number;
      readonly cursor?: string;
    },
    database: DirectorySyncDatabase,
  ) => Effect.Effect<void, unknown>;
};

export type DirectorySyncResult = {
  readonly users: number;
  readonly groups: number;
  readonly usersDelta?: string;
  readonly groupsDelta?: string;
  /** People whose membership or enabled state changed during this run. */
  readonly changedUserIds: ReadonlyArray<string>;
};

/**
 * Drop every tenant-directory membership of the given people.
 *
 * Directory grants are the only memberships a directory owns; a person's
 * account, device links and SSO identity are separate state. The reads and
 * deletes are bounded per chunk of people and return the ids whose membership
 * actually changed so only those devices wake.
 */
const dropMembershipsForUsers = (
  database: DirectorySyncDatabase,
  userIds: ReadonlyArray<string>,
): Effect.Effect<ReadonlySet<string>, unknown> =>
  Effect.gen(function* () {
    const affected = new Set<string>();

    if (userIds.length === 0) return affected;

    // A person and every group they can belong to share one tenant, and
    // membership rows key on the person, so the read and delete need no
    // tenant-wide group list (which would be unbounded on a large directory).
    for (const batch of chunk(userIds, DIRECTORY_SYNC_CHUNK_SIZE)) {
      const memberships = yield* database
        .select({ userId: schema.userGroupMember.userId })
        .from(schema.userGroupMember)
        .where(inArray(schema.userGroupMember.userId, batch));

      if (memberships.length === 0) continue;

      for (const membership of memberships) affected.add(membership.userId);

      yield* database
        .delete(schema.userGroupMember)
        .where(inArray(schema.userGroupMember.userId, batch));
    }

    return affected;
  });

/**
 * Run a provider's discovery into the tenant directory.
 *
 * The same pipeline serves every provider: each page is applied in its own
 * transaction, final reconciliation and its cursor checkpoint commit together,
 * and an authoritative listing disables people the provider no longer returns
 * (without deleting them or their device links).
 */
export const syncDirectory = <E = unknown>(
  options: DirectorySyncOptions<E>,
): Effect.Effect<DirectorySyncResult, E | DirectorySyncError | DirectorySyncTransactionError> =>
  Effect.gen(function* () {
    const { db, organizationId, directory } = options;
    const { provider } = directory;
    const timestamp = options.at ?? now();
    const changedUserIds = new Set<string>();

    if (options.syncUsersAndGroups === false) return { users: 0, groups: 0, changedUserIds: [] };

    let users = 0;
    let usersDelta: string | undefined;

    if (provider.capabilities.users) {
      const seenExternalIds = new Set<string>();
      let cursor = options.usersCursor ?? undefined;
      let complete = false;
      let authoritative = false;

      for (let page = 0; page < DIRECTORY_SYNC_MAX_PAGES; page++) {
        const result = yield* directory.discoverUsers(cursor);

        yield* db
          .transaction((tx) =>
            applyUserPage(tx, result.users, {
              organizationId,
              source: provider.userSource,
              seenExternalIds,
              changedUserIds,
              at: timestamp,
              onUser: () => {
                users++;
              },
            }),
          )
          .pipe(
            Effect.mapError(
              (cause) => new DirectorySyncTransactionError({ phase: "users", cause }),
            ),
          );

        authoritative ||= result.authoritative;

        if (!result.nextCursor) {
          usersDelta = result.deltaCursor ?? undefined;
          complete = true;
          break;
        }

        cursor = result.nextCursor;
      }

      if (!complete)
        return yield* Effect.fail(
          new DirectorySyncError({
            phase: "users",
            message: `Directory sync exceeded ${DIRECTORY_SYNC_MAX_PAGES} user pages`,
          }),
        );

      if (authoritative || options.onUsersComplete)
        yield* db
          .transaction((tx) =>
            Effect.gen(function* () {
              if (authoritative) {
                // A full listing is authoritative: every tenant directory person
                // sourced from this provider that was not seen is disabled.
                // Accounts and device links are a separate identity and are never
                // reconciled here.
                const directoryUsers = yield* tx
                  .select({
                    id: schema.user.id,
                    externalId: schema.user.externalId,
                    disabled: schema.user.disabled,
                  })
                  .from(schema.user)
                  .where(
                    and(
                      eq(schema.user.organizationId, organizationId),
                      eq(schema.user.source, provider.userSource),
                    ),
                  );

                const stale = directoryUsers.filter(
                  (user) => !user.externalId || !seenExternalIds.has(user.externalId),
                );

                for (const batch of chunk(
                  stale.filter((user) => !user.disabled).map((user) => user.id),
                  DIRECTORY_SYNC_CHUNK_SIZE,
                ))
                  yield* tx
                    .update(schema.user)
                    .set({ disabled: true, updatedAt: timestamp })
                    .where(
                      and(
                        eq(schema.user.organizationId, organizationId),
                        inArray(schema.user.id, batch),
                      ),
                    );

                const membershipsRemoved = yield* dropMembershipsForUsers(
                  tx,
                  stale.map((user) => user.id),
                );

                for (const user of stale)
                  if (!user.disabled || membershipsRemoved.has(user.id))
                    changedUserIds.add(user.id);
              }

              if (options.onUsersComplete)
                yield* options.onUsersComplete({ users, groups: 0, cursor: usersDelta }, tx);
            }),
          )
          .pipe(
            Effect.mapError(
              (cause) => new DirectorySyncTransactionError({ phase: "users", cause }),
            ),
          );
    }

    let groups = 0;
    let groupsDelta: string | undefined;

    if (provider.capabilities.groups) {
      const seenExternalIds = new Set<string>();
      let cursor = options.groupsCursor ?? undefined;
      let complete = false;
      let authoritative = false;

      for (let page = 0; page < DIRECTORY_SYNC_MAX_PAGES; page++) {
        const result = yield* directory.discoverGroups(cursor);

        yield* db
          .transaction((tx) =>
            applyGroupPage(tx, result.groups, {
              organizationId,
              source: provider.groupSource,
              seenExternalIds,
              changedUserIds,
              at: timestamp,
              authoritative: result.authoritative,
              onGroup: () => {
                groups++;
              },
            }),
          )
          .pipe(
            Effect.mapError(
              (cause) => new DirectorySyncTransactionError({ phase: "groups", cause }),
            ),
          );

        authoritative ||= result.authoritative;

        if (!result.nextCursor) {
          groupsDelta = result.deltaCursor ?? undefined;
          complete = true;
          break;
        }

        cursor = result.nextCursor;
      }

      if (!complete)
        return yield* Effect.fail(
          new DirectorySyncError({
            phase: "groups",
            message: `Directory sync exceeded ${DIRECTORY_SYNC_MAX_PAGES} group pages`,
          }),
        );

      if (authoritative || options.onGroupsComplete)
        yield* db
          .transaction((tx) =>
            Effect.gen(function* () {
              if (authoritative) {
                // Only the identity columns the sweep needs; a directory can
                // hold large descriptions that this pass never reads.
                const providerGroups = yield* tx
                  .select({ id: schema.userGroup.id, externalId: schema.userGroup.externalId })
                  .from(schema.userGroup)
                  .where(
                    and(
                      eq(schema.userGroup.organizationId, organizationId),
                      eq(schema.userGroup.source, provider.groupSource),
                    ),
                  );

                const staleGroups = providerGroups
                  .filter((group) => group.externalId && !seenExternalIds.has(group.externalId))
                  .map((group) => group.id);

                // Removing a directory group cascades its memberships and
                // unlinks any device group it drove. Those members are the
                // people whose devices must be recomputed and woken. Both
                // reads and the delete stay bounded per chunk of groups.
                for (const batch of chunk(staleGroups, DIRECTORY_SYNC_CHUNK_SIZE)) {
                  const removedMembers = yield* tx
                    .select({ userId: schema.userGroupMember.userId })
                    .from(schema.userGroupMember)
                    .where(inArray(schema.userGroupMember.groupId, batch));

                  for (const member of removedMembers) changedUserIds.add(member.userId);

                  yield* tx.delete(schema.userGroup).where(inArray(schema.userGroup.id, batch));
                }
              }

              if (options.onGroupsComplete)
                yield* options.onGroupsComplete({ users, groups, cursor: groupsDelta }, tx);
            }),
          )
          .pipe(
            Effect.mapError(
              (cause) => new DirectorySyncTransactionError({ phase: "groups", cause }),
            ),
          );
    }

    return {
      users,
      groups,
      usersDelta,
      groupsDelta,
      changedUserIds: [...changedUserIds],
    };
  });
