import { GroupId, UserId } from "@mattrax/crypto";
import { and, asc, count, eq, inArray } from "drizzle-orm";
import { Context, Data, DateTime, Effect, Layer, Option } from "effect";
import type { HttpClient } from "effect/http";
import { Db, schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  SYSTEM_AUDIT_ACTIONS,
  syncDirectoryGroupsForUsers,
  writeSystemAudit,
} from "@mattrax/mdm-core";

/**
 * Optional hook invoked after a SCIM mutation that changes a directory user or
 * its group membership. Delivery implementations push the linked devices so
 * policy converges without waiting for a poll.
 */
export type ScimMembershipNotifierHandler = (
  db: EnterpriseDb,
  organizationId: string,
  userIds: ReadonlyArray<string>,
  /** Devices linked to a user that was deleted before the notifier ran. */
  deviceIds?: ReadonlyArray<string>,
) => Effect.Effect<void, unknown, HttpClient.HttpClient>;

export class ScimMembershipNotifier extends Context.Service<
  ScimMembershipNotifier,
  ScimMembershipNotifierHandler
>()("@mattrax/enterprise-backend/ScimMembershipNotifier") {}

/**
 * Return the Apps & Books user seats a directory person holds before SCIM
 * deletes the row. Provided by the host because the release needs the tenant's
 * sealed Apps & Books token and Apple client; absent in offline tests.
 */
export type ScimSeatReleaserHandler = (
  db: EnterpriseDb,
  organizationId: string,
  userId: string,
) => Effect.Effect<
  ReadonlyArray<{ readonly adamId: string; readonly clientUserId: string | null }>,
  unknown
>;

export class ScimSeatReleaser extends Context.Service<ScimSeatReleaser, ScimSeatReleaserHandler>()(
  "@mattrax/enterprise-api/ScimSeatReleaser",
) {}

type ScimDb = Pick<EnterpriseDb, "select" | "insert" | "update" | "delete" | "query">;

/** A directory person as stored by SCIM; rendered by the HTTP codec. */
export type ScimUser = typeof schema.user.$inferSelect;

/** A directory group as stored by SCIM; rendered by the HTTP codec. */
export type ScimGroup = typeof schema.userGroup.$inferSelect;

export type ScimGroupMember = {
  readonly userId: string;
  readonly email: string;
};

export type ScimGroupView = {
  readonly group: ScimGroup;
  readonly members: ReadonlyArray<ScimGroupMember>;
};

export type ScimCreateUserInput = {
  readonly organizationId: string;
  readonly externalId?: string;
  readonly userName?: string;
  readonly name?: {
    readonly formatted?: string;
    readonly givenName?: string;
    readonly familyName?: string;
  };
};

export type ScimCreateUserResult = {
  readonly user: ScimUser;
  /** False when an existing directory person was updated for this IdP object. */
  readonly created: boolean;
};

/**
 * One decoded user PATCH instruction. The HTTP codec maps SCIM paths onto
 * these; the operations layer applies them without knowing SCIM syntax.
 */
export type ScimUserPatchInstruction =
  | { readonly type: "active"; readonly active: boolean }
  | { readonly type: "name"; readonly name: string }
  | { readonly type: "userName"; readonly userName: string };

export type ScimCreateGroupInput = {
  readonly organizationId: string;
  readonly displayName?: string;
  readonly members?: ReadonlyArray<{ readonly value: string }>;
};

/** One decoded group membership PATCH operation. */
export type ScimGroupMembershipOperation = {
  readonly op: "add" | "remove" | "replace";
  readonly members: ReadonlyArray<{ readonly value: string }>;
};

type ScimOperationStatus = 400 | 404 | 409 | 500;

/**
 * A SCIM-domain failure. `status` and `scimType` are SCIM protocol semantics,
 * not HTTP transport decisions: the HTTP codec renders them into the SCIM
 * error envelope, while migrations and repair jobs can inspect them directly.
 */
export class ScimOperationError extends Data.TaggedError("ScimOperationError")<{
  readonly status: ScimOperationStatus;
  readonly detail: string;
  readonly scimType?: "invalidSyntax" | "invalidValue" | "uniqueness";
}> {}

/**
 * A database or other infrastructure failure. It is intentionally typed so a
 * long-running migration or repair job can log, back off and retry it instead
 * of treating it as an unrecoverable defect. The HTTP adapter renders it as the
 * same generic 500 envelope as any other unexpected failure.
 */
export class ScimInfrastructureError extends Data.TaggedError("ScimInfrastructureError")<{
  readonly cause: unknown;
}> {}

export type ScimOperationFailure = ScimOperationError | ScimInfrastructureError;

const failure = (
  status: ScimOperationStatus,
  detail: string,
  scimType?: ScimOperationError["scimType"],
) => new ScimOperationError(scimType ? { status, detail, scimType } : { status, detail });

/**
 * Transport-free SCIM operations.
 *
 * Authorization precondition: every method trusts its `organizationId` input.
 * Holding `Db` (or the `ScimOperations` tag) is enough to provision any
 * organisation, so caller-side token, tenant-membership and policy checks are
 * required. The HTTP adapter performs those checks before resolving this
 * service; offline callers must enforce the same boundary themselves.
 */
/** Default page size for a SCIM list response when the client asks for none. */
export const SCIM_DEFAULT_PAGE_SIZE = 100;

/** Largest page a SCIM client may request in one response. */
export const SCIM_MAX_PAGE_SIZE = 200;

/**
 * A bounded slice of the tenant directory plus the total the client can page
 * through. SCIM list responses carry startIndex/itemsPerPage/totalResults, so
 * the adapter never materialises the whole directory for one request.
 */
export type ScimListPage<T> = {
  readonly items: ReadonlyArray<T>;
  readonly total: number;
};

const pageWindow = (startIndex: number | undefined, count: number | undefined) => {
  const start = Math.max(1, Math.trunc(startIndex ?? 1));

  // A client may ask for count=0 to read only totalResults.
  const size = Math.min(
    SCIM_MAX_PAGE_SIZE,
    Math.max(0, Math.trunc(count ?? SCIM_DEFAULT_PAGE_SIZE)),
  );

  return { limit: size, offset: start - 1 };
};

export type ScimOperationsService = {
  readonly listUsers: (input: {
    readonly organizationId: string;
    /** SCIM startIndex; 1-based, defaults to the first page. */
    readonly startIndex?: number;
    /** SCIM count; bounded by SCIM_MAX_PAGE_SIZE. */
    readonly count?: number;
  }) => Effect.Effect<ScimListPage<ScimUser>, ScimOperationFailure, HttpClient.HttpClient>;
  readonly getUser: (input: {
    readonly organizationId: string;
    readonly userId: string;
  }) => Effect.Effect<ScimUser | null, ScimOperationFailure, HttpClient.HttpClient>;
  readonly createUser: (
    input: ScimCreateUserInput,
  ) => Effect.Effect<ScimCreateUserResult, ScimOperationFailure, HttpClient.HttpClient>;
  readonly patchUser: (input: {
    readonly organizationId: string;
    readonly userId: string;
    readonly operations: ReadonlyArray<ScimUserPatchInstruction>;
  }) => Effect.Effect<ScimUser, ScimOperationFailure, HttpClient.HttpClient>;
  readonly deleteUser: (input: {
    readonly organizationId: string;
    readonly userId: string;
  }) => Effect.Effect<void, ScimOperationFailure, HttpClient.HttpClient>;
  readonly listGroups: (input: {
    readonly organizationId: string;
    /** SCIM startIndex; 1-based, defaults to the first page. */
    readonly startIndex?: number;
    /** SCIM count; bounded by SCIM_MAX_PAGE_SIZE. */
    readonly count?: number;
  }) => Effect.Effect<ScimListPage<ScimGroupView>, ScimOperationFailure, HttpClient.HttpClient>;
  readonly getGroup: (input: {
    readonly organizationId: string;
    readonly groupId: string;
  }) => Effect.Effect<ScimGroupView | null, ScimOperationFailure, HttpClient.HttpClient>;
  readonly createGroup: (
    input: ScimCreateGroupInput,
  ) => Effect.Effect<ScimGroupView, ScimOperationFailure, HttpClient.HttpClient>;
  readonly patchGroup: (input: {
    readonly organizationId: string;
    readonly groupId: string;
    readonly operations: ReadonlyArray<ScimGroupMembershipOperation>;
  }) => Effect.Effect<ScimGroupView, ScimOperationFailure, HttpClient.HttpClient>;
  readonly deleteGroup: (input: {
    readonly organizationId: string;
    readonly groupId: string;
  }) => Effect.Effect<void, ScimOperationFailure, HttpClient.HttpClient>;
};

/**
 * Effect service tag for the operations above. `layer` is derived from `Db`
 * and therefore carries the same authorization precondition: resolving it
 * grants provisioning access to every organisation. The HTTP adapter is the
 * component that authenticates the SCIM bearer token and binds it to a tenant.
 */
export class ScimOperations extends Context.Service<ScimOperations, ScimOperationsService>()(
  "@mattrax/enterprise-api/ScimOperations",
) {
  static readonly layer = Layer.effect(
    ScimOperations,
    Effect.map(Db, (db) => makeScimOperations(db)),
  );
}

const now = () => DateTime.now.pipe(Effect.map(DateTime.toDate));

type ScimMutation<A> = {
  readonly result: A;
  readonly changedUserIds: ReadonlySet<string>;
  readonly changedDeviceIds: ReadonlySet<string>;
};

const mutation = <A>(
  result: A,
  changedUserIds: ReadonlySet<string> = new Set(),
  changedDeviceIds: ReadonlySet<string> = new Set(),
): ScimMutation<A> => ({ result, changedUserIds, changedDeviceIds });

/**
 * Keep expected SCIM failures and infrastructure failures typed. Interrupts and
 * defects pass through untouched; the HTTP adapter still turns both into the
 * generic 500 response.
 */
const scimOperation = <A, E>(
  effect: Effect.Effect<A, E, HttpClient.HttpClient>,
): Effect.Effect<A, ScimOperationFailure, HttpClient.HttpClient> =>
  Effect.catch(effect, (error) =>
    Effect.fail<ScimOperationFailure>(
      error instanceof ScimOperationError ? error : new ScimInfrastructureError({ cause: error }),
    ),
  );

const listUsers = (
  db: ScimDb,
  input: { organizationId: string; startIndex?: number; count?: number },
) =>
  Effect.gen(function* () {
    const { organizationId } = input;
    const { limit, offset } = pageWindow(input.startIndex, input.count);

    const [total] = yield* db
      .select({ value: count() })
      .from(schema.user)
      .where(eq(schema.user.organizationId, organizationId));

    const users = yield* db
      .select()
      .from(schema.user)
      .where(eq(schema.user.organizationId, organizationId))
      .orderBy(asc(schema.user.email), asc(schema.user.id))
      .limit(limit)
      .offset(offset);

    return { items: users, total: Number(total?.value ?? 0) } satisfies ScimListPage<ScimUser>;
  });

const findUser = (db: ScimDb, organizationId: string, userId: string) =>
  db.query.user.findFirst({
    where: { id: userId, organizationId },
  });

const getUser = (db: ScimDb, organizationId: string, userId: string) =>
  findUser(db, organizationId, userId).pipe(Effect.map((user) => user ?? null));

const createUser = (db: EnterpriseDb, input: ScimCreateUserInput) =>
  Effect.gen(function* () {
    const { organizationId } = input;
    const email = String(input.userName ?? "")
      .trim()
      .toLowerCase();

    if (!email.includes("@"))
      return yield* Effect.fail(failure(400, "userName must be an email address"));

    const externalId = input.externalId?.trim() || undefined;

    const suppliedName =
      input.name?.formatted?.trim() ||
      [input.name?.givenName, input.name?.familyName].filter(Boolean).join(" ").trim();

    const name = suppliedName || email;

    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const timestamp = yield* now();

        // Reuse the tenant's existing row for this address (or provider object)
        // so a retried create cannot duplicate the directory person.
        let user = yield* tx.query.user.findFirst({
          where: { organizationId, email },
        });

        if (!user && externalId)
          user = yield* tx.query.user.findFirst({
            where: { organizationId, externalId },
          });

        if (user) {
          yield* tx
            .update(schema.user)
            .set({
              // Only overwrite what the IdP actually supplied.
              ...(suppliedName ? { name: suppliedName } : {}),
              ...(externalId ? { externalId } : {}),
              updatedAt: timestamp,
            })
            .where(eq(schema.user.id, user.id));

          const existing = yield* findUser(tx, organizationId, user.id);

          if (!existing) return yield* Effect.fail(failure(500, "Could not resolve the user"));

          return mutation({ user: existing, created: false } satisfies ScimCreateUserResult);
        }

        const userId = UserId.make();

        yield* tx.insert(schema.user).values({
          id: userId,
          organizationId,
          name,
          email,
          externalId: externalId ?? null,
          source: "scim",
          disabled: false,
          createdAt: timestamp,
          updatedAt: timestamp,
        });

        const created = yield* findUser(tx, organizationId, userId);

        if (!created) return yield* Effect.fail(failure(500, "Could not create the user"));

        return mutation({ user: created, created: true } satisfies ScimCreateUserResult);
      }),
    );

    return outcome.result;
  });

const patchUser = (
  db: EnterpriseDb,
  input: {
    readonly organizationId: string;
    readonly userId: string;
    readonly operations: ReadonlyArray<ScimUserPatchInstruction>;
  },
) =>
  Effect.gen(function* () {
    const { organizationId, userId } = input;

    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const current = yield* findUser(tx, organizationId, userId);

        if (!current) return yield* Effect.fail(failure(404, "User not found"));

        let name = current.name;
        let email = current.email;
        let disabled = current.disabled;

        // Validate every operation before the first write.
        for (const operation of input.operations) {
          if (operation.type === "active") disabled = !operation.active;

          if (operation.type === "name") {
            const next = operation.name.trim();

            if (next) name = next;
          }

          if (operation.type === "userName") {
            const nextEmail = operation.userName.trim().toLowerCase();

            if (!nextEmail.includes("@") || nextEmail === current.email) continue;

            const conflict = yield* tx.query.user.findFirst({
              where: { organizationId, email: nextEmail },
            });

            if (conflict && conflict.id !== userId)
              return yield* Effect.fail(failure(409, "userName is already in use", "uniqueness"));

            email = nextEmail;
          }
        }

        const timestamp = yield* now();
        const fieldsChanged =
          name !== current.name || email !== current.email || disabled !== current.disabled;
        const memberships = disabled
          ? yield* tx
              .select({ userId: schema.userGroupMember.userId })
              .from(schema.userGroupMember)
              .where(eq(schema.userGroupMember.userId, userId))
          : [];

        if (fieldsChanged)
          yield* tx
            .update(schema.user)
            .set({ name, email, disabled, updatedAt: timestamp })
            .where(and(eq(schema.user.id, userId), eq(schema.user.organizationId, organizationId)));
        else if (memberships.length > 0)
          yield* tx
            .update(schema.user)
            .set({ updatedAt: timestamp })
            .where(and(eq(schema.user.id, userId), eq(schema.user.organizationId, organizationId)));

        // A disabled directory person must not retain group-derived access.
        if (memberships.length > 0)
          yield* tx.delete(schema.userGroupMember).where(eq(schema.userGroupMember.userId, userId));

        const updated = yield* findUser(tx, organizationId, userId);

        if (!updated) return yield* Effect.fail(failure(404, "User not found"));

        const changedUserIds = new Set<string>();

        if (fieldsChanged || memberships.length > 0) changedUserIds.add(userId);

        return mutation(updated, changedUserIds);
      }),
    );

    yield* reconcileMembership(
      db,
      organizationId,
      outcome.changedUserIds,
      outcome.changedDeviceIds,
    );

    return outcome.result;
  });

const deleteUser = (db: EnterpriseDb, organizationId: string, userId: string) =>
  Effect.gen(function* () {
    // Delete is permanent and cascades the local seat rows, so any seat Apple
    // still holds must be disassociated first. A failed release aborts the
    // delete instead of stranding a licence that no longer has a local record.
    const releaser = yield* Effect.serviceOption(ScimSeatReleaser);

    if (Option.isSome(releaser)) {
      const released = yield* releaser.value(db, organizationId, userId).pipe(
        Effect.mapError(
          (cause) =>
            new ScimInfrastructureError({
              cause:
                cause instanceof Error
                  ? cause
                  : new Error(
                      "The Apps & Books seat could not be released before deleting the person.",
                    ),
            }),
        ),
      );

      for (const seat of released)
        yield* writeSystemAudit(db, {
          organizationId,
          action: SYSTEM_AUDIT_ACTIONS.vppUserLicenceReleased,
          targetType: "directoryUser",
          targetId: userId,
          metadata: {
            adamId: seat.adamId,
            clientUserId: seat.clientUserId,
            reason: "user-deleted",
          },
        }).pipe(Effect.catch(() => Effect.void));
    }

    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const current = yield* findUser(tx, organizationId, userId);

        if (!current) return yield* Effect.fail(failure(404, "User not found"));

        // A user VPP seat is held by the Apple Account, not the directory row.
        // Deleting the person would cascade the only local record of it.
        const [activeLicence] = yield* tx
          .select({ userId: schema.userVppAssignment.userId })
          .from(schema.userVppAssignment)
          .where(
            and(
              eq(schema.userVppAssignment.organizationId, organizationId),
              eq(schema.userVppAssignment.userId, userId),
              eq(schema.userVppAssignment.state, "assigned"),
            ),
          )
          .limit(1);

        if (activeLicence)
          return yield* Effect.fail(
            failure(
              409,
              "Release the Apps & Books user licence before deleting this directory person.",
            ),
          );

        // Capture linked devices before the cascade removes device_user.
        const linkedDevices = yield* tx
          .select({ deviceId: schema.deviceUser.deviceId })
          .from(schema.deviceUser)
          .where(
            and(
              eq(schema.deviceUser.organizationId, organizationId),
              eq(schema.deviceUser.userId, userId),
            ),
          );

        yield* tx
          .delete(schema.user)
          .where(and(eq(schema.user.id, userId), eq(schema.user.organizationId, organizationId)));

        return mutation(
          undefined,
          new Set([userId]),
          new Set(linkedDevices.map((device) => device.deviceId)),
        );
      }),
    );

    yield* reconcileMembership(
      db,
      organizationId,
      outcome.changedUserIds,
      outcome.changedDeviceIds,
    );
  });

/**
 * Directory members resolved from tenant-scoped user rows. Membership rows
 * themselves carry no organisation, so the user join is the isolation boundary.
 */
const groupMemberRows = (db: ScimDb, organizationId: string, groupIds?: ReadonlyArray<string>) =>
  Effect.gen(function* () {
    if (groupIds && groupIds.length === 0) return [];

    const scope = groupIds
      ? and(
          eq(schema.user.organizationId, organizationId),
          inArray(schema.userGroupMember.groupId, [...groupIds]),
        )
      : eq(schema.user.organizationId, organizationId);

    return yield* db
      .select({
        groupId: schema.userGroupMember.groupId,
        userId: schema.user.id,
        email: schema.user.email,
      })
      .from(schema.userGroupMember)
      .innerJoin(schema.user, eq(schema.user.id, schema.userGroupMember.userId))
      .where(scope);
  });

const listGroups = (
  db: ScimDb,
  input: { organizationId: string; startIndex?: number; count?: number },
) =>
  Effect.gen(function* () {
    const { organizationId } = input;
    const { limit, offset } = pageWindow(input.startIndex, input.count);

    const [total] = yield* db
      .select({ value: count() })
      .from(schema.userGroup)
      .where(eq(schema.userGroup.organizationId, organizationId));

    const groups = yield* db
      .select()
      .from(schema.userGroup)
      .where(eq(schema.userGroup.organizationId, organizationId))
      .orderBy(asc(schema.userGroup.name), asc(schema.userGroup.id))
      .limit(limit)
      .offset(offset);

    // Members are read for the page's groups only, not the whole directory.
    const members = yield* groupMemberRows(
      db,
      organizationId,
      groups.map((group) => group.id),
    );

    return {
      items: groups.map((group) => ({
        group,
        members: members.filter((member) => member.groupId === group.id),
      })),
      total: Number(total?.value ?? 0),
    } satisfies ScimListPage<ScimGroupView>;
  });

const findGroup = (db: ScimDb, organizationId: string, groupId: string) =>
  Effect.gen(function* () {
    const group = yield* db.query.userGroup.findFirst({
      where: { id: groupId, organizationId },
    });

    if (!group) return null;

    const members = yield* groupMemberRows(db, organizationId, [groupId]);

    return { group, members } satisfies ScimGroupView;
  });

const getGroup = (db: ScimDb, organizationId: string, groupId: string) =>
  findGroup(db, organizationId, groupId);

const validMemberIds = (
  db: ScimDb,
  organizationId: string,
  members: ReadonlyArray<{ value: string }>,
) =>
  Effect.gen(function* () {
    const ids = [...new Set(members.map((member) => member.value))];

    if (ids.length === 0) return [];

    const valid = yield* db
      .select({ userId: schema.user.id })
      .from(schema.user)
      .where(and(eq(schema.user.organizationId, organizationId), inArray(schema.user.id, ids)));

    const allowed = new Set(valid.map((row) => row.userId));

    return ids.filter((userId) => allowed.has(userId));
  });

const createGroup = (db: EnterpriseDb, input: ScimCreateGroupInput) =>
  Effect.gen(function* () {
    const { organizationId } = input;
    const name = String(input.displayName ?? "").trim();

    if (!name) return yield* Effect.fail(failure(400, "displayName is required"));

    const members = Array.isArray(input.members) ? input.members : [];
    const groupId = GroupId.make();

    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const timestamp = yield* now();
        const memberIds = yield* validMemberIds(tx, organizationId, members);

        yield* tx.insert(schema.userGroup).values({
          id: groupId,
          organizationId,
          name,
          createdAt: timestamp,
          updatedAt: timestamp,
        });

        if (memberIds.length > 0)
          yield* tx
            .insert(schema.userGroupMember)
            .ignore()
            .values(memberIds.map((userId) => ({ groupId, userId })));

        const created = yield* findGroup(tx, organizationId, groupId);

        if (!created) return yield* Effect.fail(failure(500, "Could not create group"));

        return mutation(created, new Set(memberIds));
      }),
    );

    yield* reconcileMembership(
      db,
      organizationId,
      outcome.changedUserIds,
      outcome.changedDeviceIds,
    );

    return outcome.result;
  });

const replaceGroupMembers = (
  db: ScimDb,
  organizationId: string,
  groupId: string,
  members: ReadonlyArray<{ value: string }>,
) =>
  Effect.gen(function* () {
    const group = yield* db.query.userGroup.findFirst({
      where: { id: groupId, organizationId },
    });

    if (!group) return yield* Effect.fail(failure(404, "Group not found"));

    const previous = yield* db
      .select({ userId: schema.userGroupMember.userId })
      .from(schema.userGroupMember)
      .where(eq(schema.userGroupMember.groupId, groupId));
    const memberIds = yield* validMemberIds(db, organizationId, members);

    // All member validation happens before the old collection is removed.
    yield* db.delete(schema.userGroupMember).where(eq(schema.userGroupMember.groupId, groupId));

    if (memberIds.length > 0)
      yield* db
        .insert(schema.userGroupMember)
        .ignore()
        .values(memberIds.map((userId) => ({ groupId, userId })));

    yield* db
      .update(schema.userGroup)
      .set({ updatedAt: yield* now() })
      .where(eq(schema.userGroup.id, groupId));

    const updated = yield* findGroup(db, organizationId, groupId);

    if (!updated) return yield* Effect.fail(failure(404, "Group not found"));

    return mutation(updated, new Set([...previous.map((row) => row.userId), ...memberIds]));
  });

const applyGroupMembershipOperation = (
  db: ScimDb,
  organizationId: string,
  groupId: string,
  operation: ScimGroupMembershipOperation,
) =>
  Effect.gen(function* () {
    if (operation.op === "replace")
      return yield* replaceGroupMembers(db, organizationId, groupId, operation.members);

    const group = yield* db.query.userGroup.findFirst({
      where: { id: groupId, organizationId },
    });

    if (!group) return yield* Effect.fail(failure(404, "Group not found"));

    const ids =
      operation.op === "remove"
        ? [...new Set(operation.members.map((member) => member.value))]
        : yield* validMemberIds(db, organizationId, operation.members);
    const changedUserIds = new Set<string>();

    if (operation.op === "add") {
      if (ids.length > 0) {
        yield* db
          .insert(schema.userGroupMember)
          .ignore()
          .values(ids.map((userId) => ({ groupId, userId })));

        for (const userId of ids) changedUserIds.add(userId);
      }
    } else if (ids.length > 0) {
      const removed = yield* db
        .select({ userId: schema.userGroupMember.userId })
        .from(schema.userGroupMember)
        .where(
          and(
            eq(schema.userGroupMember.groupId, groupId),
            inArray(schema.userGroupMember.userId, ids),
          ),
        );

      if (removed.length > 0) {
        yield* db.delete(schema.userGroupMember).where(
          and(
            eq(schema.userGroupMember.groupId, groupId),
            inArray(
              schema.userGroupMember.userId,
              removed.map((row) => row.userId),
            ),
          ),
        );

        for (const row of removed) changedUserIds.add(row.userId);
      }
    }

    yield* db
      .update(schema.userGroup)
      .set({ updatedAt: yield* now() })
      .where(eq(schema.userGroup.id, groupId));

    const updated = yield* findGroup(db, organizationId, groupId);

    if (!updated) return yield* Effect.fail(failure(404, "Group not found"));

    return mutation(updated, changedUserIds);
  });

const patchGroup = (
  db: EnterpriseDb,
  input: {
    readonly organizationId: string;
    readonly groupId: string;
    readonly operations: ReadonlyArray<ScimGroupMembershipOperation>;
  },
) =>
  Effect.gen(function* () {
    const { organizationId, groupId } = input;

    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const group = yield* tx.query.userGroup.findFirst({
          where: { id: groupId, organizationId },
        });

        if (!group) return yield* Effect.fail(failure(404, "Group not found"));

        const changedUserIds = new Set<string>();

        for (const operation of input.operations) {
          const applied = yield* applyGroupMembershipOperation(
            tx,
            organizationId,
            groupId,
            operation,
          );

          for (const userId of applied.changedUserIds) changedUserIds.add(userId);
        }

        const updated = yield* findGroup(tx, organizationId, groupId);

        if (!updated) return yield* Effect.fail(failure(404, "Group not found"));

        return mutation(updated, changedUserIds);
      }),
    );

    yield* reconcileMembership(
      db,
      organizationId,
      outcome.changedUserIds,
      outcome.changedDeviceIds,
    );

    return outcome.result;
  });

const deleteGroup = (db: EnterpriseDb, organizationId: string, groupId: string) =>
  Effect.gen(function* () {
    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const group = yield* tx.query.userGroup.findFirst({
          where: { id: groupId, organizationId },
        });

        if (!group) return mutation(undefined);

        const members = yield* tx
          .select({ userId: schema.userGroupMember.userId })
          .from(schema.userGroupMember)
          .where(eq(schema.userGroupMember.groupId, groupId));

        yield* tx
          .delete(schema.userGroup)
          .where(
            and(
              eq(schema.userGroup.id, groupId),
              eq(schema.userGroup.organizationId, organizationId),
            ),
          );

        return mutation(undefined, new Set(members.map((row) => row.userId)));
      }),
    );

    yield* reconcileMembership(
      db,
      organizationId,
      outcome.changedUserIds,
      outcome.changedDeviceIds,
    );
  });

/**
 * Directory membership drives linked device groups. Re-materialise the groups
 * the changed people can affect before waking devices, so group-targeted
 * policies are already correct when they check in; a failure is logged rather
 * than failing the IdP's request. Only the touched groups are recomputed, not
 * every directory-linked group in the tenant.
 */
const reconcileMembership = (
  db: EnterpriseDb,
  organizationId: string,
  changedUserIds: ReadonlySet<string>,
  changedDeviceIds: ReadonlySet<string>,
) =>
  Effect.gen(function* () {
    if (changedUserIds.size === 0) return;

    yield* syncDirectoryGroupsForUsers(db, organizationId, [...changedUserIds], {
      // A deleted person's device links cascade away with the user, so the
      // recompute cannot find their groups from the remaining state. The
      // devices captured before the delete name them instead.
      deviceIds: [...changedDeviceIds],
    }).pipe(
      Effect.catch((error) => Effect.logWarning("SCIM directory group refresh failed", error)),
    );

    const notifier = yield* Effect.serviceOption(ScimMembershipNotifier);

    if (Option.isSome(notifier))
      yield* notifier
        .value(db, organizationId, [...changedUserIds], [...changedDeviceIds])
        .pipe(Effect.catch((error) => Effect.logWarning("SCIM membership refresh failed", error)));
  });

/**
 * Domain operations behind SCIM. Every method is transport-free, so a
 * migration or repair job can provision directory users and groups through the
 * same rules the SCIM adapter uses.
 *
 * Authorization precondition: this constructor only checks that the caller has
 * a `Db` handle. It does not verify SCIM tokens, tenant membership or policy.
 * Any caller holding the database can target any `organizationId`; use the
 * HTTP adapter, or enforce the same authorization boundary before calling it.
 */
export function makeScimOperations(db: EnterpriseDb): ScimOperationsService {
  return {
    listUsers: (input) => scimOperation(listUsers(db, input)),
    getUser: (input) => scimOperation(getUser(db, input.organizationId, input.userId)),
    createUser: (input) => scimOperation(createUser(db, input)),
    patchUser: (input) => scimOperation(patchUser(db, input)),
    deleteUser: (input) => scimOperation(deleteUser(db, input.organizationId, input.userId)),
    listGroups: (input) => scimOperation(listGroups(db, input)),
    getGroup: (input) => scimOperation(getGroup(db, input.organizationId, input.groupId)),
    createGroup: (input) => scimOperation(createGroup(db, input)),
    patchGroup: (input) => scimOperation(patchGroup(db, input)),
    deleteGroup: (input) => scimOperation(deleteGroup(db, input.organizationId, input.groupId)),
  };
}
