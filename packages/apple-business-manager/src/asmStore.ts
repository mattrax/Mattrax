import type { Effect } from "effect";

/**
 * Persistence port for Apple School Manager (ASM).
 *
 * Like the ABM port, this package owns the Apple protocol and reconciliation
 * rules but not the tenant tables. The host supplies a Drizzle adapter from
 * `@mattrax/enterprise-backend`, so the vendor client never imports the schema
 * or a database handle.
 *
 * ASM has two independent credentials: the API account used for devices/ADE
 * and the Roster API OAuth grant used for users and classes. They are stored
 * separately so rotating one never invalidates the other.
 */

export type AsmStatus = "unconfigured" | "active" | "error";

export type AsmProfileStatus = "unassigned" | "assigned" | "removed" | "unknown";

export type AsmEnrollmentState = "ASSIGNED" | "UNASSIGNED" | "REMOVED";

/** Shared iPad settings exposed by the education settings panel. */
export type AsmSharedIpadSettings = {
  /** Expected resident users; `null` keeps Apple's default (10). */
  readonly maximumUsers: number | null;
  /** Show only the temporary session option on the Shared iPad sign-in screen. */
  readonly temporarySessionOnly: boolean;
  /** Inactivity timeout for a temporary session; `null` uses Apple's default. */
  readonly temporarySessionTimeoutSeconds: number | null;
  /** Allow the Guest button without a Managed Apple Account. */
  readonly guestSessionAllowed: boolean;
  /** @deprecated Stored for API compatibility; Shared iPad has no honest iCloud switch and it is not delivered. */
  readonly allowIcloud: boolean;
};

export type AsmRosterCounts = {
  readonly users: number;
  readonly classes: number;
};

/** The tenant's ASM credentials and sync state. */
export type AsmTenantRecord = {
  readonly organizationId: string;
  readonly encryptedApiCredential: string | null;
  readonly apiCredentialExpiresAt: Date | null;
  readonly appleOrgId: string | null;
  readonly appleOrgName: string | null;
  readonly mdmServerId: string | null;
  readonly profileUuid: string | null;
  readonly status: AsmStatus;
  readonly lastSyncedAt: Date | null;
  readonly lastError: string | null;
  readonly encryptedRosterCredential: string | null;
  readonly rosterAccessTokenExpiresAt: Date | null;
  readonly rosterOrgId: string | null;
  readonly rosterOrgName: string | null;
  readonly rosterStatus: AsmStatus;
  readonly rosterLastSyncedAt: Date | null;
  readonly rosterLastAttemptedAt: Date | null;
  readonly rosterLastError: string | null;
  readonly rosterLastCounts: AsmRosterCounts | null;
  readonly educationEnabled: boolean;
  readonly sharedIpadSettings: AsmSharedIpadSettings | null;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

/** Fields a caller may change on the tenant record. */
export type AsmTenantPatch = Partial<{
  encryptedApiCredential: string | null;
  apiCredentialExpiresAt: Date | null;
  appleOrgId: string | null;
  appleOrgName: string | null;
  mdmServerId: string | null;
  profileUuid: string | null;
  status: AsmStatus;
  lastSyncedAt: Date | null;
  lastError: string | null;
  encryptedRosterCredential: string | null;
  rosterAccessTokenExpiresAt: Date | null;
  rosterOrgId: string | null;
  rosterOrgName: string | null;
  rosterStatus: AsmStatus;
  rosterLastSyncedAt: Date | null;
  rosterLastAttemptedAt: Date | null;
  rosterLastError: string | null;
  rosterLastCounts: AsmRosterCounts | null;
  educationEnabled: boolean;
  sharedIpadSettings: AsmSharedIpadSettings | null;
  updatedAt: Date;
}>;

/** A device Apple reported, or reported previously. */
export type AsmDeviceRecord = {
  readonly organizationId: string;
  readonly serial: string;
  readonly asmDeviceId: string | null;
  readonly model: string | null;
  readonly deviceFamily: string | null;
  readonly os: string | null;
  readonly profileStatus: AsmProfileStatus;
  readonly assignedProfileUuid: string | null;
  readonly enrollmentState: AsmEnrollmentState;
  readonly assignedServerId: string | null;
  readonly deviceId: string | null;
  readonly lastSeenAt: Date | null;
  readonly raw: unknown;
  readonly createdAt: Date;
  readonly updatedAt: Date;
};

/** Fields the sync may change on an existing ASM device row. */
export type AsmDevicePatch = Partial<{
  asmDeviceId: string | null;
  model: string | null;
  deviceFamily: string | null;
  os: string | null;
  profileStatus: AsmProfileStatus;
  assignedProfileUuid: string | null;
  enrollmentState: AsmEnrollmentState;
  assignedServerId: string | null;
  deviceId: string | null;
  lastSeenAt: Date | null;
  raw: unknown;
  updatedAt: Date;
}>;

/** A new ASM device row. Fields the sync omits take the table defaults. */
export type AsmDeviceInsert = AsmDevicePatch & {
  readonly serial: string;
  readonly createdAt: Date;
};

/**
 * Tenant-scoped persistence used by the ASM service. Every method is scoped by
 * the organisation id supplied by the caller; no method can read another
 * tenant.
 */
export interface AsmStore {
  readonly loadTenant: (organizationId: string) => Effect.Effect<AsmTenantRecord | undefined, unknown>;

  /** Insert a tenant with the host's defaults plus `patch`. */
  readonly insertTenant: (organizationId: string, patch: AsmTenantPatch) => Effect.Effect<void, unknown>;

  /** Update an existing tenant; does nothing when the row is absent. */
  readonly updateTenant: (organizationId: string, patch: AsmTenantPatch) => Effect.Effect<void, unknown>;

  /** Delete both ASM credentials and the ASM device inventory. */
  readonly deleteTenant: (organizationId: string) => Effect.Effect<void, unknown>;

  readonly listDevices: (
    organizationId: string,
  ) => Effect.Effect<ReadonlyArray<AsmDeviceRecord>, unknown>;

  readonly findDevice: (
    organizationId: string,
    serial: string,
  ) => Effect.Effect<AsmDeviceRecord | undefined, unknown>;

  readonly insertDevice: (
    organizationId: string,
    device: AsmDeviceInsert,
  ) => Effect.Effect<void, unknown>;

  readonly updateDevice: (
    organizationId: string,
    serial: string,
    patch: AsmDevicePatch,
  ) => Effect.Effect<void, unknown>;

  /** Map serials to the linked tenant `device` row ids; absent serials are omitted. */
  readonly deviceIdsBySerial: (
    organizationId: string,
    serials: ReadonlyArray<string>,
  ) => Effect.Effect<ReadonlyMap<string, string>, unknown>;
}
