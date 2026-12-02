import { and, eq, gt, gte, inArray, isNull, lt, or, sql } from "drizzle-orm";
import { Effect } from "effect";
import { ApplicationId } from "@mattrax/crypto";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import type {
  VppAssetInsert,
  VppSeatReleaseInsert,
  VppStore,
  VppSyncCheckpoint,
} from "@mattrax/apple-business-manager";

/**
 * Drizzle adapter for the Apps and Books persistence port.
 *
 * This is the only place the VPP sync and licence accounting know the tenant
 * table names. The package service supplies the Apple protocol and licence
 * rules; the host supplies the schema.
 */

const now = () => new Date();

/** Rows per tenant-scoped IN list; well under MySQL's placeholder limit. */
const STALE_CHUNK_SIZE = 1_000;

/**
 * The checkpoint column is untyped JSON, so a row written by another version
 * is ignored instead of being trusted as this shape.
 */
const syncCheckpoint = (value: unknown): VppSyncCheckpoint | null => {
  if (!value || typeof value !== "object") return null;

  const record = value as { readonly fingerprint?: unknown; readonly completed?: unknown };

  return typeof record.fingerprint === "string" &&
    typeof record.completed === "number" &&
    Number.isInteger(record.completed) &&
    record.completed >= 0
    ? { fingerprint: record.fingerprint, completed: record.completed }
    : null;
};

const assetValues = (organizationId: string, asset: VppAssetInsert) => ({
  organizationId,
  adamId: asset.adamId,
  name: asset.name ?? `App ${asset.adamId}`,
  bundleId: asset.bundleId ?? null,
  totalLicenses: asset.totalLicenses ?? 0,
  availableLicenses: asset.availableLicenses ?? 0,
  assignedLicenses: asset.assignedLicenses ?? 0,
  retiredLicenses: asset.retiredLicenses ?? 0,
  pricingParam: asset.pricingParam ?? null,
  deviceAssignable: asset.deviceAssignable ?? false,
  revocable: asset.revocable ?? false,
  productType: asset.productType ?? null,
  supportedPlatforms: asset.supportedPlatforms ?? null,
  lastSyncedAt: asset.lastSyncedAt ?? null,
  createdAt: asset.createdAt,
  updatedAt: asset.updatedAt ?? asset.createdAt,
});

export const makeVppStore = (db: EnterpriseDb): VppStore => ({
  loadTenant: (organizationId) =>
    Effect.gen(function* () {
      const row = yield* db.query.vppToken.findFirst({ where: { organizationId } });

      return row ? { ...row, syncCheckpoint: syncCheckpoint(row.syncCheckpoint) } : undefined;
    }),

  listTenants: () =>
    Effect.gen(function* () {
      const rows = yield* db.select().from(schema.vppToken);

      return rows.map((row) => ({ ...row, syncCheckpoint: syncCheckpoint(row.syncCheckpoint) }));
    }),

  insertTenant: (organizationId, patch) =>
    Effect.gen(function* () {
      const timestamp = now();

      yield* db.insert(schema.vppToken).values({
        organizationId,
        encryptedToken: "",
        status: "unconfigured",
        ...patch,
        createdAt: timestamp,
        updatedAt: timestamp,
      });
    }),

  updateTenant: (organizationId, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.vppToken)
        .set({ ...patch, updatedAt: patch.updatedAt ?? now() })
        .where(eq(schema.vppToken.organizationId, organizationId));
    }),

  deleteTenant: (organizationId) =>
    Effect.gen(function* () {
      yield* db.delete(schema.vppToken).where(eq(schema.vppToken.organizationId, organizationId));
      yield* db
        .delete(schema.deviceVppAssignment)
        .where(eq(schema.deviceVppAssignment.organizationId, organizationId));
      yield* db
        .delete(schema.userVppAssignment)
        .where(eq(schema.userVppAssignment.organizationId, organizationId));
      yield* db.delete(schema.vppAsset).where(eq(schema.vppAsset.organizationId, organizationId));
    }),

  listCatalogue: (organizationId) =>
    Effect.gen(function* () {
      const rows = yield* db
        .select()
        .from(schema.application)
        .where(eq(schema.application.organizationId, organizationId));

      return rows.map((row) => ({
        id: row.id,
        name: row.name,
        bundleId: row.bundleId,
        storeId: row.storeId,
      }));
    }),

  insertCatalogue: (organizationId, entry) =>
    Effect.gen(function* () {
      const timestamp = now();

      yield* db.insert(schema.application).values({
        id: ApplicationId.make(),
        organizationId,
        name: entry.name,
        platform: entry.platform,
        bundleId: entry.bundleId,
        version: entry.version,
        source: entry.source,
        manifestUrl: entry.manifestUrl,
        storeId: entry.storeId,
        fileName: entry.fileName,
        contentType: entry.contentType,
        size: entry.size,
        sha256: entry.sha256,
        r2Key: entry.r2Key,
        notes: entry.notes,
        createdAt: timestamp,
        updatedAt: timestamp,
      });
    }),

  updateCatalogue: (organizationId, id, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.application)
        .set({ ...patch, updatedAt: now() })
        .where(
          and(eq(schema.application.organizationId, organizationId), eq(schema.application.id, id)),
        );
    }),

  listAssets: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.vppAsset)
        .where(eq(schema.vppAsset.organizationId, organizationId));
    }),

  findAsset: (organizationId, adamId) =>
    Effect.gen(function* () {
      return yield* db.query.vppAsset.findFirst({ where: { organizationId, adamId } });
    }),

  insertAsset: (organizationId, asset) =>
    Effect.gen(function* () {
      yield* db.insert(schema.vppAsset).values(assetValues(organizationId, asset));
    }),

  writeAssetChunk: (organizationId, chunk, checkpoint) =>
    Effect.gen(function* () {
      const timestamp = now();

      yield* db.transaction((tx) =>
        Effect.gen(function* () {
          if (chunk.assets.length > 0)
            // One statement per chunk; MySQL checks the tenant-scoped Apple id
            // and updates the existing row in place, keeping its createdAt.
            yield* tx
              .insert(schema.vppAsset)
              .values(chunk.assets.map((asset) => assetValues(organizationId, asset)))
              .onDuplicateKeyUpdate({
                set: {
                  name: sql`values(${schema.vppAsset.name})`,
                  bundleId: sql`values(${schema.vppAsset.bundleId})`,
                  totalLicenses: sql`values(${schema.vppAsset.totalLicenses})`,
                  availableLicenses: sql`values(${schema.vppAsset.availableLicenses})`,
                  assignedLicenses: sql`values(${schema.vppAsset.assignedLicenses})`,
                  retiredLicenses: sql`values(${schema.vppAsset.retiredLicenses})`,
                  pricingParam: sql`values(${schema.vppAsset.pricingParam})`,
                  deviceAssignable: sql`values(${schema.vppAsset.deviceAssignable})`,
                  revocable: sql`values(${schema.vppAsset.revocable})`,
                  productType: sql`values(${schema.vppAsset.productType})`,
                  supportedPlatforms: sql`values(${schema.vppAsset.supportedPlatforms})`,
                  lastSyncedAt: sql`values(${schema.vppAsset.lastSyncedAt})`,
                  updatedAt: sql`values(${schema.vppAsset.updatedAt})`,
                },
              });

          if (chunk.catalogue.length > 0)
            yield* tx.insert(schema.application).values(
              chunk.catalogue.map((entry) => ({
                id: ApplicationId.make(),
                organizationId,
                name: entry.name,
                platform: entry.platform,
                bundleId: entry.bundleId,
                version: entry.version,
                source: entry.source,
                manifestUrl: entry.manifestUrl,
                storeId: entry.storeId,
                fileName: entry.fileName,
                contentType: entry.contentType,
                size: entry.size,
                sha256: entry.sha256,
                r2Key: entry.r2Key,
                notes: entry.notes,
                createdAt: timestamp,
                updatedAt: timestamp,
              })),
            );

          // The checkpoint commits with the chunk, so a failure cannot claim
          // rows were written when they rolled back.
          yield* tx
            .update(schema.vppToken)
            .set({ syncCheckpoint: checkpoint, updatedAt: timestamp })
            .where(eq(schema.vppToken.organizationId, organizationId));
        }),
      );
    }),

  markAssetsUnavailable: (organizationId, adamIds) =>
    Effect.gen(function* () {
      for (let index = 0; index < adamIds.length; index += STALE_CHUNK_SIZE) {
        const batch = adamIds.slice(index, index + STALE_CHUNK_SIZE);
        const timestamp = now();

        yield* db
          .update(schema.vppAsset)
          .set({
            totalLicenses: 0,
            availableLicenses: 0,
            assignedLicenses: 0,
            retiredLicenses: 0,
            lastSyncedAt: timestamp,
            updatedAt: timestamp,
          })
          .where(
            and(
              eq(schema.vppAsset.organizationId, organizationId),
              inArray(schema.vppAsset.adamId, batch),
              // An asset that was already zeroed by an earlier sync is left
              // untouched, matching how ABM skips already-removed devices.
              or(
                gt(schema.vppAsset.totalLicenses, 0),
                gt(schema.vppAsset.availableLicenses, 0),
                gt(schema.vppAsset.assignedLicenses, 0),
                gt(schema.vppAsset.retiredLicenses, 0),
              ),
            ),
          );
      }
    }),

  updateAsset: (organizationId, adamId, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.vppAsset)
        .set(patch)
        .where(
          and(
            eq(schema.vppAsset.organizationId, organizationId),
            eq(schema.vppAsset.adamId, adamId),
          ),
        );
    }),

  findDevice: (organizationId, deviceId) =>
    Effect.gen(function* () {
      return yield* db.query.device.findFirst({ where: { id: deviceId, organizationId } });
    }),

  findDevices: (organizationId, deviceIds) =>
    Effect.gen(function* () {
      if (deviceIds.length === 0) return [];

      return yield* db
        .select()
        .from(schema.device)
        .where(
          and(
            eq(schema.device.organizationId, organizationId),
            inArray(schema.device.id, [...deviceIds]),
          ),
        );
    }),

  findAssignment: (organizationId, deviceId, adamId) =>
    Effect.gen(function* () {
      return yield* db.query.deviceVppAssignment.findFirst({
        where: { organizationId, deviceId, adamId },
      });
    }),

  insertAssignment: (organizationId, assignment) =>
    Effect.gen(function* () {
      const values: typeof schema.deviceVppAssignment.$inferInsert = {
        organizationId,
        deviceId: assignment.deviceId,
        adamId: assignment.adamId,
        serial: assignment.serial ?? "",
        pricingParam: assignment.pricingParam ?? null,
        state: assignment.state ?? "assigned",
        eventId: assignment.eventId ?? null,
        lastError: assignment.lastError ?? null,
        createdAt: assignment.createdAt,
        updatedAt: assignment.updatedAt ?? assignment.createdAt,
      };

      yield* db.insert(schema.deviceVppAssignment).values(values);
    }),

  listAssignments: (organizationId, adamId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.deviceVppAssignment)
        .where(
          and(
            eq(schema.deviceVppAssignment.organizationId, organizationId),
            eq(schema.deviceVppAssignment.adamId, adamId),
          ),
        );
    }),

  insertAssignments: (organizationId, assignments) =>
    Effect.gen(function* () {
      if (assignments.length === 0) return;

      yield* db.insert(schema.deviceVppAssignment).values(
        assignments.map((assignment) => ({
          organizationId,
          deviceId: assignment.deviceId,
          adamId: assignment.adamId,
          serial: assignment.serial ?? "",
          pricingParam: assignment.pricingParam ?? null,
          state: assignment.state ?? "assigned",
          eventId: assignment.eventId ?? null,
          lastError: assignment.lastError ?? null,
          createdAt: assignment.createdAt,
          updatedAt: assignment.updatedAt ?? assignment.createdAt,
        })),
      );
    }),

  updateAssignment: (organizationId, deviceId, adamId, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.deviceVppAssignment)
        .set(patch)
        .where(
          and(
            eq(schema.deviceVppAssignment.organizationId, organizationId),
            eq(schema.deviceVppAssignment.deviceId, deviceId),
            eq(schema.deviceVppAssignment.adamId, adamId),
          ),
        );
    }),

  findUser: (organizationId, userId) =>
    Effect.gen(function* () {
      const [user] = yield* db
        .select({
          id: schema.user.id,
          email: schema.user.email,
          name: schema.user.name,
          disabled: schema.user.disabled,
          appleAccount: schema.user.appleAccount,
        })
        .from(schema.user)
        .where(and(eq(schema.user.organizationId, organizationId), eq(schema.user.id, userId)))
        .limit(1);

      return user;
    }),

  findUsers: (organizationId, userIds) =>
    Effect.gen(function* () {
      if (userIds.length === 0) return [];

      return yield* db
        .select({
          id: schema.user.id,
          email: schema.user.email,
          name: schema.user.name,
          disabled: schema.user.disabled,
          appleAccount: schema.user.appleAccount,
        })
        .from(schema.user)
        .where(
          and(
            eq(schema.user.organizationId, organizationId),
            inArray(schema.user.id, [...userIds]),
          ),
        );
    }),

  findUserAssignment: (organizationId, userId, adamId) =>
    Effect.gen(function* () {
      return yield* db.query.userVppAssignment.findFirst({
        where: { organizationId, userId, adamId },
      });
    }),

  listUserAssignments: (organizationId, adamId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.userVppAssignment)
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.adamId, adamId),
          ),
        );
    }),

  listInactiveUserAssignments: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select({
          organizationId: schema.userVppAssignment.organizationId,
          userId: schema.userVppAssignment.userId,
          adamId: schema.userVppAssignment.adamId,
          clientUserId: schema.userVppAssignment.clientUserId,
          pricingParam: schema.userVppAssignment.pricingParam,
          scopeGroupIds: schema.userVppAssignment.scopeGroupIds,
          state: schema.userVppAssignment.state,
          eventId: schema.userVppAssignment.eventId,
          lastError: schema.userVppAssignment.lastError,
          createdAt: schema.userVppAssignment.createdAt,
          updatedAt: schema.userVppAssignment.updatedAt,
        })
        .from(schema.userVppAssignment)
        .innerJoin(schema.user, eq(schema.user.id, schema.userVppAssignment.userId))
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.state, "assigned"),
            eq(schema.user.disabled, true),
          ),
        );
    }),

  listPendingUserAssignments: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.userVppAssignment)
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.state, "pending"),
          ),
        );
    }),

  listActiveUserAssignments: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.userVppAssignment)
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            inArray(schema.userVppAssignment.state, ["assigned", "pending"]),
          ),
        );
    }),

  listUserGroupMemberships: (organizationId, userIds) =>
    Effect.gen(function* () {
      if (userIds.length === 0) return [];

      return yield* db
        .select({
          groupId: schema.userGroupMember.groupId,
          userId: schema.userGroupMember.userId,
        })
        .from(schema.userGroupMember)
        .innerJoin(schema.userGroup, eq(schema.userGroup.id, schema.userGroupMember.groupId))
        .where(
          and(
            eq(schema.userGroup.organizationId, organizationId),
            inArray(schema.userGroupMember.userId, [...userIds]),
          ),
        );
    }),

  reserveUserAsset: (organizationId, adamId, count) =>
    Effect.map(
      db
        .update(schema.vppAsset)
        .set({
          availableLicenses: sql`${schema.vppAsset.availableLicenses} - ${count}`,
        })
        .where(
          and(
            eq(schema.vppAsset.organizationId, organizationId),
            eq(schema.vppAsset.adamId, adamId),
            gte(schema.vppAsset.availableLicenses, count),
          ),
        ),
      (result) => Number(result.affectedRows) > 0,
    ),

  releaseUserAsset: (organizationId, adamId, count) =>
    Effect.map(
      db
        .update(schema.vppAsset)
        .set({
          availableLicenses: sql`${schema.vppAsset.availableLicenses} + ${count}`,
        })
        .where(
          and(
            eq(schema.vppAsset.organizationId, organizationId),
            eq(schema.vppAsset.adamId, adamId),
          ),
        ),
      () => undefined,
    ),

  incrementUserAssetAssigned: (organizationId, adamId, count) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.vppAsset)
        .set({
          assignedLicenses: sql`${schema.vppAsset.assignedLicenses} + ${count}`,
        })
        .where(
          and(
            eq(schema.vppAsset.organizationId, organizationId),
            eq(schema.vppAsset.adamId, adamId),
          ),
        );
    }),

  releaseAssignedUserAsset: (organizationId, adamId, count) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.vppAsset)
        .set({
          availableLicenses: sql`${schema.vppAsset.availableLicenses} + ${count}`,
          assignedLicenses: sql`${schema.vppAsset.assignedLicenses} - ${count}`,
        })
        .where(
          and(
            eq(schema.vppAsset.organizationId, organizationId),
            eq(schema.vppAsset.adamId, adamId),
          ),
        );
    }),

  claimUserAssignmentRelease: (organizationId, userId, adamId) =>
    Effect.gen(function* () {
      const [row] = yield* db
        .select({ state: schema.userVppAssignment.state })
        .from(schema.userVppAssignment)
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.userId, userId),
            eq(schema.userVppAssignment.adamId, adamId),
            inArray(schema.userVppAssignment.state, ["assigned", "pending"]),
          ),
        )
        .limit(1);

      if (!row) return undefined;

      const result = yield* db
        .update(schema.userVppAssignment)
        .set({ state: "releasing", updatedAt: now() })
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.userId, userId),
            eq(schema.userVppAssignment.adamId, adamId),
            eq(schema.userVppAssignment.state, row.state),
          ),
        );

      return Number(result.affectedRows) > 0 ? (row.state as "assigned" | "pending") : undefined;
    }),

  completeUserAssignmentRelease: (organizationId, userId, adamId, state, eventId) =>
    Effect.map(
      db.transaction((tx) =>
        Effect.gen(function* () {
          const result = yield* tx
            .update(schema.userVppAssignment)
            .set({
              state: "revoked",
              lastError: null,
              eventId,
              updatedAt: now(),
            })
            .where(
              and(
                eq(schema.userVppAssignment.organizationId, organizationId),
                eq(schema.userVppAssignment.userId, userId),
                eq(schema.userVppAssignment.adamId, adamId),
                eq(schema.userVppAssignment.state, "releasing"),
              ),
            );

          if (Number(result.affectedRows) === 0) return false;

          const [asset] = yield* tx
            .select({
              availableLicenses: schema.vppAsset.availableLicenses,
              assignedLicenses: schema.vppAsset.assignedLicenses,
            })
            .from(schema.vppAsset)
            .where(
              and(
                eq(schema.vppAsset.organizationId, organizationId),
                eq(schema.vppAsset.adamId, adamId),
              ),
            )
            .limit(1);

          if (asset)
            yield* tx
              .update(schema.vppAsset)
              .set(
                state === "assigned"
                  ? {
                      availableLicenses: asset.availableLicenses + 1,
                      assignedLicenses: Math.max(0, asset.assignedLicenses - 1),
                    }
                  : { availableLicenses: asset.availableLicenses + 1 },
              )
              .where(
                and(
                  eq(schema.vppAsset.organizationId, organizationId),
                  eq(schema.vppAsset.adamId, adamId),
                ),
              );

          return true;
        }),
      ),
      (result) => result,
    ),

  failUserAssignmentRelease: (organizationId, userId, adamId, state, message) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.userVppAssignment)
        .set({ state, lastError: message, updatedAt: now() })
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.userId, userId),
            eq(schema.userVppAssignment.adamId, adamId),
            eq(schema.userVppAssignment.state, "releasing"),
          ),
        );
    }),

  insertUserSeatReleases: (organizationId, releases) =>
    Effect.gen(function* () {
      if (releases.length === 0) return;
      const timestamp = now();

      yield* db
        .insert(schema.userVppSeatRelease)
        .ignore()
        .values(
          releases.map((release: VppSeatReleaseInsert) => ({
            id: crypto.randomUUID(),
            organizationId,
            userId: release.userId,
            adamId: release.adamId,
            clientUserId: release.clientUserId,
            state: release.state,
            reason: release.reason,
            attempts: 0,
            lastError: null,
            claimedAt: null,
            releasedAt: null,
            createdAt: release.createdAt ?? timestamp,
            updatedAt: timestamp,
          })),
        );
    }),

  listPendingUserSeatReleases: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.userVppSeatRelease)
        .where(
          and(
            eq(schema.userVppSeatRelease.organizationId, organizationId),
            isNull(schema.userVppSeatRelease.releasedAt),
          ),
        );
    }),

  claimUserSeatRelease: (organizationId, id, staleBefore) =>
    Effect.gen(function* () {
      const timestamp = now();

      const result = yield* db
        .update(schema.userVppSeatRelease)
        .set({ claimedAt: timestamp, updatedAt: timestamp })
        .where(
          and(
            eq(schema.userVppSeatRelease.organizationId, organizationId),
            eq(schema.userVppSeatRelease.id, id),
            isNull(schema.userVppSeatRelease.releasedAt),
            or(
              isNull(schema.userVppSeatRelease.claimedAt),
              lt(schema.userVppSeatRelease.claimedAt, staleBefore),
            ),
          ),
        );

      if (Number(result.affectedRows) === 0) return undefined;

      const [row] = yield* db
        .select()
        .from(schema.userVppSeatRelease)
        .where(eq(schema.userVppSeatRelease.id, id))
        .limit(1);

      return row;
    }),

  completeUserSeatRelease: (organizationId, id) =>
    Effect.map(
      db.transaction((tx) =>
        Effect.gen(function* () {
          const [row] = yield* tx
            .select()
            .from(schema.userVppSeatRelease)
            .where(
              and(
                eq(schema.userVppSeatRelease.organizationId, organizationId),
                eq(schema.userVppSeatRelease.id, id),
                isNull(schema.userVppSeatRelease.releasedAt),
              ),
            )
            .limit(1);

          if (!row) return false;

          const result = yield* tx
            .update(schema.userVppSeatRelease)
            .set({ releasedAt: now(), claimedAt: null, updatedAt: now() })
            .where(
              and(
                eq(schema.userVppSeatRelease.organizationId, organizationId),
                eq(schema.userVppSeatRelease.id, id),
                isNull(schema.userVppSeatRelease.releasedAt),
              ),
            );

          if (Number(result.affectedRows) === 0) return false;

          const [asset] = yield* tx
            .select({
              availableLicenses: schema.vppAsset.availableLicenses,
              assignedLicenses: schema.vppAsset.assignedLicenses,
            })
            .from(schema.vppAsset)
            .where(
              and(
                eq(schema.vppAsset.organizationId, organizationId),
                eq(schema.vppAsset.adamId, row.adamId),
              ),
            )
            .limit(1);

          if (asset)
            yield* tx
              .update(schema.vppAsset)
              .set(
                row.state === "assigned"
                  ? {
                      availableLicenses: asset.availableLicenses + 1,
                      assignedLicenses: Math.max(0, asset.assignedLicenses - 1),
                    }
                  : { availableLicenses: asset.availableLicenses + 1 },
              )
              .where(
                and(
                  eq(schema.vppAsset.organizationId, organizationId),
                  eq(schema.vppAsset.adamId, row.adamId),
                ),
              );

          return true;
        }),
      ),
      (result) => result,
    ),

  failUserSeatRelease: (organizationId, id, message) =>
    Effect.gen(function* () {
      const timestamp = now();

      yield* db
        .update(schema.userVppSeatRelease)
        .set({
          attempts: sql`${schema.userVppSeatRelease.attempts} + 1`,
          lastError: message,
          claimedAt: null,
          updatedAt: timestamp,
        })
        .where(
          and(
            eq(schema.userVppSeatRelease.organizationId, organizationId),
            eq(schema.userVppSeatRelease.id, id),
          ),
        );
    }),

  insertUserAssignment: (organizationId, assignment) =>
    Effect.gen(function* () {
      const values: typeof schema.userVppAssignment.$inferInsert = {
        organizationId,
        userId: assignment.userId,
        adamId: assignment.adamId,
        clientUserId: assignment.clientUserId,
        pricingParam: assignment.pricingParam ?? null,
        scopeGroupIds: assignment.scopeGroupIds ?? null,
        state: assignment.state ?? "assigned",
        eventId: assignment.eventId ?? null,
        lastError: assignment.lastError ?? null,
        createdAt: assignment.createdAt,
        updatedAt: assignment.updatedAt ?? assignment.createdAt,
      };

      yield* db.insert(schema.userVppAssignment).values(values);
    }),

  insertUserAssignments: (organizationId, assignments) =>
    Effect.gen(function* () {
      if (assignments.length === 0) return;

      yield* db.insert(schema.userVppAssignment).values(
        assignments.map((assignment) => ({
          organizationId,
          userId: assignment.userId,
          adamId: assignment.adamId,
          clientUserId: assignment.clientUserId,
          pricingParam: assignment.pricingParam ?? null,
          scopeGroupIds: assignment.scopeGroupIds ?? null,
          state: assignment.state ?? "assigned",
          eventId: assignment.eventId ?? null,
          lastError: assignment.lastError ?? null,
          createdAt: assignment.createdAt,
          updatedAt: assignment.updatedAt ?? assignment.createdAt,
        })),
      );
    }),

  updateUserAssignment: (organizationId, userId, adamId, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.userVppAssignment)
        .set(patch)
        .where(
          and(
            eq(schema.userVppAssignment.organizationId, organizationId),
            eq(schema.userVppAssignment.userId, userId),
            eq(schema.userVppAssignment.adamId, adamId),
          ),
        );
    }),
});
