import type { Effect } from "effect";

/**
 * Persistence port for Apple Apps and Books (VPP).
 *
 * The service owns the Apple protocol, licence accounting and catalogue
 * reconciliation; this port is the only way it touches tenant rows. A host
 * implements it with its own database (see `@mattrax/enterprise-backend`), so
 * the vendor client has no Drizzle or schema dependency.
 */

export type VppStatus = "unconfigured" | "active" | "error";

export type VppAssignmentState = "assigned" | "revoked" | "failed";

/** User assignments also wait for Apple's asynchronous event. */
export type VppUserAssignmentState =
  | "assigned"
  | "pending"
  | "releasing"
  | "revoked"
  | "failed";

/** The tenant's stored content token and sync state. */
export type VppTenantRecord = {
  readonly organizationId: string;
  readonly encryptedToken: string;
  readonly tokenExpiry: Date | null;
  readonly appleOrgId: string | null;
  readonly status: VppStatus;
  readonly lastSyncedAt: Date | null;
  readonly lastError: string | null;
  readonly syncCheckpoint: VppSyncCheckpoint | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

/**
 * Progress of a licence sync. The fingerprint identifies the remote inventory
 * being applied, so a checkpoint is only reused for the same listing; the
 * completed count is the number of chunks already written.
 */
export type VppSyncCheckpoint = {
  readonly fingerprint: string;
  readonly completed: number;
};

export type VppTenantPatch = Partial<{
  encryptedToken: string;
  tokenExpiry: Date | null;
  appleOrgId: string | null;
  status: VppStatus;
  lastSyncedAt: Date | null;
  lastError: string | null;
  syncCheckpoint: VppSyncCheckpoint | null;
  updatedAt: Date;
}>;

/** The catalogue columns licence sync needs to match a purchased app. */
export type VppCatalogueEntry = {
  readonly id: string;
  readonly name: string;
  readonly bundleId: string | null;
  readonly storeId: string | null;
};

/** Fields a purchased app may update on an existing catalogue entry. */
export type VppCataloguePatch = Partial<{
  name: string;
  bundleId: string | null;
}>;

/**
 * A catalogue entry the sync creates for a purchased App Store app.
 *
 * The port carries the full provenance, not just the display fields: every
 * adapter must create an Apple store entry with no uploaded artefact, so a
 * second host cannot produce a row the install UI cannot use.
 */
export type VppCatalogueInsert = {
  readonly name: string;
  readonly bundleId: string | null;
  readonly storeId: string;
  readonly platform: "apple";
  readonly source: "store";
  readonly version: null;
  readonly manifestUrl: null;
  readonly fileName: null;
  readonly contentType: null;
  readonly size: null;
  readonly sha256: null;
  readonly r2Key: null;
  readonly notes: string;
};

/** A licence pool reported by Apple. */
export type VppAssetRecord = {
  readonly organizationId: string;
  readonly adamId: string;
  readonly name: string;
  readonly bundleId: string | null;
  readonly totalLicenses: number;
  readonly availableLicenses: number;
  readonly assignedLicenses: number;
  readonly retiredLicenses: number;
  readonly pricingParam: string | null;
  readonly deviceAssignable: boolean;
  readonly revocable: boolean;
  readonly productType: string | null;
  /** Opaque Apple JSON; the tenant column is untyped. */
  readonly supportedPlatforms: unknown;
  readonly lastSyncedAt: Date | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

export type VppAssetPatch = Partial<{
  name: string;
  bundleId: string | null;
  totalLicenses: number;
  availableLicenses: number;
  assignedLicenses: number;
  retiredLicenses: number;
  pricingParam: string | null;
  deviceAssignable: boolean;
  revocable: boolean;
  productType: string | null;
  supportedPlatforms: unknown;
  lastSyncedAt: Date | null;
  updatedAt: Date;
}>;

export type VppAssetInsert = VppAssetPatch & {
  readonly adamId: string;
  readonly createdAt: Date;
};

/** The device columns licence assignment needs. */
export type VppDeviceRecord = {
  readonly id: string;
  readonly serial: string | null;
};

/** A device-to-asset assignment row. */
export type VppAssignmentRecord = {
  readonly organizationId: string;
  readonly deviceId: string;
  readonly adamId: string;
  readonly serial: string;
  readonly pricingParam: string | null;
  readonly state: VppAssignmentState;
  readonly eventId: string | null;
  readonly lastError: string | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

export type VppAssignmentPatch = Partial<{
  serial: string;
  pricingParam: string | null;
  state: VppAssignmentState;
  eventId: string | null;
  lastError: string | null;
  updatedAt: Date;
}>;

export type VppAssignmentInsert = VppAssignmentPatch & {
  readonly deviceId: string;
  readonly adamId: string;
  readonly createdAt: Date;
};

/** The directory columns user licence assignment needs. */
export type VppUserRecord = {
  readonly id: string;
  readonly email: string;
  readonly name: string;
  readonly disabled: boolean;
  /** Explicit Apple Account; the service falls back to `email` when unset. */
  readonly appleAccount?: string | null;
};

/** A user-to-asset assignment row. */
export type VppUserAssignmentRecord = {
  readonly organizationId: string;
  readonly userId: string;
  readonly adamId: string;
  readonly clientUserId: string | null;
  readonly pricingParam: string | null;
  /** User-group ids that granted the seat; empty for a direct assignment. */
  readonly scopeGroupIds?: ReadonlyArray<string> | null;
  /** First sweep observation outside every granting group. */
  readonly scopeMissingAt?: Date | null;
  readonly state: VppUserAssignmentState;
  readonly eventId: string | null;
  readonly lastError: string | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

export type VppUserAssignmentPatch = Partial<{
  clientUserId: string | null;
  pricingParam: string | null;
  scopeGroupIds: ReadonlyArray<string> | null;
  scopeMissingAt: Date | null;
  state: VppUserAssignmentState;
  eventId: string | null;
  lastError: string | null;
  updatedAt: Date;
}>;

type VppUserAssignmentInsertBase = Omit<VppUserAssignmentPatch, "state" | "clientUserId"> & {
  readonly userId: string;
  readonly adamId: string;
  readonly createdAt: Date;
};

/** Active rows name the Apple Account the seat is keyed by; failures may not. */
export type VppUserAssignmentInsert =
  | (VppUserAssignmentInsertBase & {
      readonly state: "assigned" | "pending" | "revoked";
      readonly clientUserId: string;
    })
  | (VppUserAssignmentInsertBase & {
      readonly state: "failed";
      readonly clientUserId: string | null;
    });

/** A seat whose directory row was deleted before Apple confirmed release. */
export type VppSeatReleaseRecord = {
  readonly id: string;
  readonly organizationId: string;
  readonly userId: string | null;
  readonly adamId: string;
  readonly clientUserId: string;
  readonly state: "assigned" | "pending";
  readonly reason: "user-deleted" | "user-merged";
  readonly attempts: number;
  readonly lastError: string | null;
  readonly claimedAt: Date | null;
  readonly releasedAt: Date | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

export type VppSeatReleaseInsert = {
  readonly userId: string | null;
  readonly adamId: string;
  readonly clientUserId: string;
  readonly state: "assigned" | "pending";
  readonly reason: "user-deleted" | "user-merged";
  readonly createdAt: Date;
};

/**
 * Tenant-scoped persistence used by the Apps and Books service. `listTenants`
 * is the only cross-tenant read, and it exists solely for the scheduled sync.
 */
export interface VppStore {
  readonly loadTenant: (
    organizationId: string,
  ) => Effect.Effect<VppTenantRecord | undefined, unknown>;

  /**
   * Every tenant token, including unconfigured and errored rows. The scheduled
   * sync filters for the due/active subset itself.
   */
  readonly listTenants: () => Effect.Effect<ReadonlyArray<VppTenantRecord>, unknown>;

  /**
   * Insert a tenant with the host's defaults plus `patch`. The service always
   * includes `updatedAt`, so adapters only need to persist it.
   */
  readonly insertTenant: (
    organizationId: string,
    patch: VppTenantPatch,
  ) => Effect.Effect<void, unknown>;

  /**
   * Update an existing tenant; does nothing when the row is absent. The
   * service always includes `updatedAt`, so adapters only need to persist it.
   */
  readonly updateTenant: (
    organizationId: string,
    patch: VppTenantPatch,
  ) => Effect.Effect<void, unknown>;

  /** Delete the token, its licence pools and device/user assignments. */
  readonly deleteTenant: (organizationId: string) => Effect.Effect<void, unknown>;

  readonly listCatalogue: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<VppCatalogueEntry>, unknown>;

  readonly insertCatalogue: (
    organizationId: string,
    entry: VppCatalogueInsert,
  ) => Effect.Effect<void, unknown>;

  readonly updateCatalogue: (
    organizationId: string,
    id: string,
    patch: VppCataloguePatch,
  ) => Effect.Effect<void, unknown>;

  readonly listAssets: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<VppAssetRecord>, unknown>;

  readonly findAsset: (
    organizationId: string,
    adamId: string,
  ) => Effect.Effect<VppAssetRecord | undefined, unknown>;

  readonly insertAsset: (
    organizationId: string,
    asset: VppAssetInsert,
  ) => Effect.Effect<void, unknown>;

  /**
   * Write one chunk of the licence inventory, any catalogue entries the chunk
   * creates, and its checkpoint in one transaction.
   *
   * Assets are upserted on the tenant-scoped Apple id and catalogue rows are
   * only created for apps that had none, so replaying a chunk is safe and an
   * interrupted sync resumes after the last committed chunk.
   */
  readonly writeAssetChunk: (
    organizationId: string,
    chunk: {
      readonly assets: ReadonlyArray<VppAssetInsert>;
      readonly catalogue: ReadonlyArray<VppCatalogueInsert>;
    },
    checkpoint: VppSyncCheckpoint,
  ) => Effect.Effect<void, unknown>;

  /**
   * Zero the availability of assets Apple no longer reports, in one statement.
   * The rows stay so assignment history and device records keep their names,
   * and a row already zeroed by an earlier sync is not rewritten.
   */
  readonly markAssetsUnavailable: (
    organizationId: string,
    adamIds: ReadonlyArray<string>,
  ) => Effect.Effect<void, unknown>;

  readonly updateAsset: (
    organizationId: string,
    adamId: string,
    patch: VppAssetPatch,
  ) => Effect.Effect<void, unknown>;

  readonly findDevice: (
    organizationId: string,
    deviceId: string,
  ) => Effect.Effect<VppDeviceRecord | undefined, unknown>;

  /** Load a fan-out target set in one query. */
  readonly findDevices: (
    organizationId: string,
    deviceIds: ReadonlyArray<string>,
  ) => Effect.Effect<ReadonlyArray<VppDeviceRecord>, unknown>;

  readonly findAssignment: (
    organizationId: string,
    deviceId: string,
    adamId: string,
  ) => Effect.Effect<VppAssignmentRecord | undefined, unknown>;

  readonly insertAssignment: (
    organizationId: string,
    assignment: VppAssignmentInsert,
  ) => Effect.Effect<void, unknown>;

  /** Every assignment for one asset, so a fan-out need not look up each device. */
  readonly listAssignments: (
    organizationId: string,
    adamId: string,
  ) => Effect.Effect<ReadonlyArray<VppAssignmentRecord>, unknown>;

  readonly insertAssignments: (
    organizationId: string,
    assignments: ReadonlyArray<VppAssignmentInsert>,
  ) => Effect.Effect<void, unknown>;

  readonly updateAssignment: (
    organizationId: string,
    deviceId: string,
    adamId: string,
    patch: VppAssignmentPatch,
  ) => Effect.Effect<void, unknown>;

  readonly findUser: (
    organizationId: string,
    userId: string,
  ) => Effect.Effect<VppUserRecord | undefined, unknown>;

  /** Load a fan-out target set of directory people in one query. */
  readonly findUsers: (
    organizationId: string,
    userIds: ReadonlyArray<string>,
  ) => Effect.Effect<ReadonlyArray<VppUserRecord>, unknown>;

  readonly findUserAssignment: (
    organizationId: string,
    userId: string,
    adamId: string,
  ) => Effect.Effect<VppUserAssignmentRecord | undefined, unknown>;

  /** Every user assignment for one asset, so a fan-out can detect conflicts. */
  readonly listUserAssignments: (
    organizationId: string,
    adamId: string,
  ) => Effect.Effect<ReadonlyArray<VppUserAssignmentRecord>, unknown>;

  /**
   * Assigned user licences whose directory person is disabled. The scheduled
   * sync returns these seats to Apple rather than leaving them stranded.
   */
  readonly listInactiveUserAssignments: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<VppUserAssignmentRecord>, unknown>;

  /** Every user assignment whose Apple event has not settled yet. */
  readonly listPendingUserAssignments: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<VppUserAssignmentRecord>, unknown>;

  /** Every active (assigned or pending) user assignment in the tenant. */
  readonly listActiveUserAssignments: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<VppUserAssignmentRecord>, unknown>;

  /** Current group membership for the given directory people. */
  readonly listUserGroupMemberships: (
    organizationId: string,
    userIds: ReadonlyArray<string>,
  ) => Effect.Effect<ReadonlyArray<{ readonly groupId: string; readonly userId: string }>, unknown>;

  /**
   * Atomically reduce a user-assignable pool. The service reserves before it
   * calls Apple so two concurrent assigns cannot both spend the last seat.
   */
  readonly reserveUserAsset: (
    organizationId: string,
    adamId: string,
    count: number,
  ) => Effect.Effect<boolean, unknown>;

  /** Return reservations that Apple did not convert into an assignment. */
  readonly releaseUserAsset: (
    organizationId: string,
    adamId: string,
    count: number,
  ) => Effect.Effect<void, unknown>;

  /** Add completed user assignments to the assigned counter atomically. */
  readonly incrementUserAssetAssigned: (
    organizationId: string,
    adamId: string,
    count: number,
  ) => Effect.Effect<void, unknown>;

  /** Return an assigned user seat to the pool and decrement assigned atomically. */
  readonly releaseAssignedUserAsset: (
    organizationId: string,
    adamId: string,
    count: number,
  ) => Effect.Effect<void, unknown>;

  /**
   * Atomically move an active row to `releasing`. Returns the state it held
   * when this caller won; undefined when another caller already owns it.
   */
  readonly claimUserAssignmentRelease: (
    organizationId: string,
    userId: string,
    adamId: string,
  ) => Effect.Effect<"assigned" | "pending" | undefined, unknown>;

  /** Complete a claimed release and move its counters in one transaction. */
  readonly completeUserAssignmentRelease: (
    organizationId: string,
    userId: string,
    adamId: string,
    state: "assigned" | "pending",
    eventId: string | null,
  ) => Effect.Effect<boolean, unknown>;

  /** Give a claimed row back when Apple rejected the disassociation. */
  readonly failUserAssignmentRelease: (
    organizationId: string,
    userId: string,
    adamId: string,
    state: "assigned" | "pending",
    message: string,
  ) => Effect.Effect<void, unknown>;

  /** Queue a seat whose directory row is about to disappear. */
  readonly insertUserSeatReleases: (
    organizationId: string,
    releases: ReadonlyArray<VppSeatReleaseInsert>,
  ) => Effect.Effect<void, unknown>;

  readonly listPendingUserSeatReleases: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<VppSeatReleaseRecord>, unknown>;

  /** Claim one queued release for this sweep; undefined when another owns it. */
  readonly claimUserSeatRelease: (
    organizationId: string,
    id: string,
    staleBefore: Date,
  ) => Effect.Effect<VppSeatReleaseRecord | undefined, unknown>;

  /** Mark a queued release complete and move its counters once. */
  readonly completeUserSeatRelease: (
    organizationId: string,
    id: string,
  ) => Effect.Effect<boolean, unknown>;

  readonly failUserSeatRelease: (
    organizationId: string,
    id: string,
    message: string,
  ) => Effect.Effect<void, unknown>;

  readonly insertUserAssignment: (
    organizationId: string,
    assignment: VppUserAssignmentInsert,
  ) => Effect.Effect<void, unknown>;

  readonly insertUserAssignments: (
    organizationId: string,
    assignments: ReadonlyArray<VppUserAssignmentInsert>,
  ) => Effect.Effect<void, unknown>;

  readonly updateUserAssignment: (
    organizationId: string,
    userId: string,
    adamId: string,
    patch: VppUserAssignmentPatch,
  ) => Effect.Effect<void, unknown>;
}
