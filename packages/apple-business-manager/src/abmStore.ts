import type { Effect } from "effect";

/**
 * Persistence port for Apple Business Manager (ABM/ADE).
 *
 * The package owns the Apple protocol and the reconciliation rules, but not the
 * tenant tables. A deployment supplies this port from its own database adapter
 * (see `@mattrax/enterprise-backend`), so the vendor client never imports
 * Drizzle, the schema, or a database handle.
 *
 * Types are narrowed to exactly the columns the reconciliation reads and
 * writes; adding a column to the underlying table does not change this port.
 */

export type AbmCredentialType = "abm_api" | "legacy_dep";

export type AbmStatus = "unconfigured" | "active" | "error";

export type AbmProfileStatus = "unassigned" | "assigned" | "removed" | "unknown";

export type AbmEnrollmentState = "ASSIGNED" | "UNASSIGNED" | "REMOVED";

/** The tenant's stored credential and sync state. */
export type AbmTenantRecord = {
  readonly organizationId: string;
  readonly credentialType: AbmCredentialType;
  readonly encryptedToken: string;
  readonly tokenExpiry: Date | null;
  readonly appleOrgId: string | null;
  readonly appleOrgName: string | null;
  readonly mdmServerId: string | null;
  readonly profileUuid: string | null;
  readonly status: AbmStatus;
  readonly lastSyncedAt: Date | null;
  readonly lastError: string | null;
  /** Progress of an interrupted inventory sync, cleared on completion. */
  readonly syncCheckpoint: AbmSyncCheckpoint | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

/** Fields a caller may change on the tenant record. */
export type AbmSyncCheckpoint = {
  readonly fingerprint: string;
  readonly completed: number;
};

export type AbmTenantPatch = Partial<{
  credentialType: AbmCredentialType;
  encryptedToken: string;
  tokenExpiry: Date | null;
  appleOrgId: string | null;
  appleOrgName: string | null;
  mdmServerId: string | null;
  profileUuid: string | null;
  status: AbmStatus;
  lastSyncedAt: Date | null;
  lastError: string | null;
  syncCheckpoint: AbmSyncCheckpoint | null;
  updatedAt: Date;
}>;

/** A device Apple reported, or reported previously. */
export type AbmDeviceRecord = {
  readonly organizationId: string;
  readonly serial: string;
  readonly abmDeviceId: string | null;
  readonly model: string | null;
  readonly deviceFamily: string | null;
  readonly os: string | null;
  readonly profileStatus: AbmProfileStatus;
  readonly assignedProfileUuid: string | null;
  readonly enrollmentState: AbmEnrollmentState;
  readonly assignedServerId: string | null;
  readonly deviceId: string | null;
  readonly lastSeenAt: Date | null;
  readonly raw: unknown;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

/** Fields the sync may change on an existing ABM device row. */
export type AbmDevicePatch = Partial<{
  abmDeviceId: string | null;
  model: string | null;
  deviceFamily: string | null;
  os: string | null;
  profileStatus: AbmProfileStatus;
  assignedProfileUuid: string | null;
  enrollmentState: AbmEnrollmentState;
  assignedServerId: string | null;
  deviceId: string | null;
  lastSeenAt: Date | null;
  raw: unknown;
  updatedAt: Date;
}>;

/** A new ABM device row. Fields the sync omits take the table defaults. */
export type AbmDeviceInsert = AbmDevicePatch & {
  readonly serial: string;
  readonly createdAt: Date;
};

/**
 * Tenant-scoped persistence used by the ABM service. Every method is scoped by
 * the organization id supplied by the caller; no method can read another
 * tenant.
 */
export interface AbmStore {
  readonly loadTenant: (
    organizationId: string,
  ) => Effect.Effect<AbmTenantRecord | undefined, unknown>;

  /**
   * Insert a tenant with the host's defaults plus `patch`. The service always
   * includes `updatedAt`, so adapters only need to persist it.
   */
  readonly insertTenant: (
    organizationId: string,
    patch: AbmTenantPatch,
  ) => Effect.Effect<void, unknown>;

  /**
   * Update an existing tenant; does nothing when the row is absent. The
   * service always includes `updatedAt`, so adapters only need to persist it.
   */
  readonly updateTenant: (
    organizationId: string,
    patch: AbmTenantPatch,
  ) => Effect.Effect<void, unknown>;

  /** Delete the tenant credential and its ABM inventory. */
  readonly deleteTenant: (organizationId: string) => Effect.Effect<void, unknown>;

  readonly listDevices: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<AbmDeviceRecord>, unknown>;

  readonly findDevice: (
    organizationId: string,
    serial: string,
  ) => Effect.Effect<AbmDeviceRecord | undefined, unknown>;

  readonly insertDevice: (
    organizationId: string,
    device: AbmDeviceInsert,
  ) => Effect.Effect<void, unknown>;

  readonly updateDevice: (
    organizationId: string,
    serial: string,
    patch: AbmDevicePatch,
  ) => Effect.Effect<void, unknown>;

  /**
   * Write one chunk of remote devices and its checkpoint atomically.
   *
   * Rows are upserted on the tenant-scoped serial, so replaying a chunk (or a
   * whole sync) is idempotent and an interrupted sync resumes after the last
   * committed chunk. The checkpoint is only valid for the inventory whose
   * fingerprint it records.
   */
  readonly writeDeviceChunk: (
    organizationId: string,
    devices: ReadonlyArray<AbmDeviceInsert>,
    checkpoint: AbmSyncCheckpoint,
  ) => Effect.Effect<void, unknown>;

  /**
   * Mark the given serials as removed in one statement. Serials already marked
   * removed are left untouched, so the sync can report the same state again
   * without churning its updated timestamp.
   */
  readonly markDevicesRemoved: (
    organizationId: string,
    serials: ReadonlyArray<string>,
  ) => Effect.Effect<void, unknown>;

  /** Map serials to the linked tenant `device` row ids; absent serials are omitted. */
  readonly deviceIdsBySerial: (
    organizationId: string,
    serials: ReadonlyArray<string>,
  ) => Effect.Effect<ReadonlyMap<string, string>, unknown>;
}
