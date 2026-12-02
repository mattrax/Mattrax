import { Effect, Predicate } from "effect";
import {
  AppleBusinessManagerError,
  createAbmClient,
  parseAppleDate,
} from "./appleBusinessManager.js";
import type { AppleApiConfig } from "./appleBusinessManager.js";
import {
  describeAsmError,
  openAsmApiCredential,
  openAsmRosterCredential,
  parseAsmApiCredential,
  parseAsmRosterCredential,
  sealAsmCredential,
} from "./asmCredential.js";
import type {
  AsmApiCredential,
  AsmApiTokenUpload,
  AsmRosterCredential,
  AsmRosterTokenUpload,
} from "./asmCredential.js";
import {
  getAsmRosterOrganization,
  listAsmRosterClasses,
  listAsmRosterUsers,
  mapAsmRoster,
  refreshAsmRosterAccessToken,
} from "./asmRoster.js";
import type { AsmRosterMapping, AsmRosterSnapshot } from "./asmRoster.js";
import type {
  AsmDevicePatch,
  AsmDeviceRecord,
  AsmRosterCounts,
  AsmSharedIpadSettings,
  AsmStore,
  AsmTenantPatch,
  AsmTenantRecord,
} from "./asmStore.js";

/**
 * Tenant-scoped Apple School Manager operations.
 *
 * The vendor HTTP lives in `asmRoster.ts` and the ABM client; every row read
 * and write goes through the `AsmStore` port. The host supplies the adapter, so
 * this module has no Drizzle, schema or database dependency.
 */

const now = () => new Date();

const fail = (kind: AppleBusinessManagerError["kind"], message: string, cause?: unknown) =>
  new AppleBusinessManagerError({ kind, message, cause });

const notConfigured = () =>
  fail("not_configured", "Apple School Manager is not configured for this tenant.");

const mapAppleError = <A, R>(effect: Effect.Effect<A, unknown, R>) =>
  effect.pipe(
    Effect.mapError((cause) =>
      cause instanceof AppleBusinessManagerError
        ? cause
        : fail("upstream", describeAsmError(cause), cause),
    ),
  );

export type AppleSchoolManagerRow = AsmTenantRecord;

export type AsmDeviceRow = AsmDeviceRecord;

const iso = (value: Date | null | undefined) =>
  value == null ? null : (value instanceof Date ? value : new Date(value)).toISOString();

const OS_BY_FAMILY = {
  Mac: "macOS",
  iPhone: "iOS",
  iPad: "iPadOS",
  iPod: "iOS",
  AppleTV: "tvOS",
  Watch: "watchOS",
  Vision: "visionOS",
} satisfies Record<string, string>;

const OS_FAMILY = new Map(Object.entries(OS_BY_FAMILY));

/** Safe default when the caller does not supply settings. */
export const DEFAULT_ASM_SHARED_IPAD_SETTINGS: AsmSharedIpadSettings = {
  maximumUsers: null,
  temporarySessionOnly: false,
  temporarySessionTimeoutSeconds: null,
  guestSessionAllowed: true,
  allowIcloud: true,
};

const SHARED_IPAD_LIMITS = {
  maximumUsers: { min: 1, max: 1000 },
  temporarySessionTimeoutSeconds: { min: 30, max: 129_600 },
} as const;

/**
 * Validate Settings → Management's Shared iPad values before they are stored.
 * Apple rejects the whole settings command for an out-of-range value, so a bad
 * input is a request error rather than a silently ignored option.
 */
export const validateAsmSharedIpadSettings = (
  input: Partial<AsmSharedIpadSettings>,
): Effect.Effect<AsmSharedIpadSettings, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const supplied: AsmSharedIpadSettings = {
      ...DEFAULT_ASM_SHARED_IPAD_SETTINGS,
      ...input,
    };

    // A temporary-session-only iPad only offers guest sessions, so turning
    // guest sessions off contradicts it. Resident-user capacity is still
    // stored so toggling the mode back restores the tenant's value; the
    // Settings compiler omits ResidentUsers while temporary-only is active.
    if (supplied.temporarySessionOnly && !supplied.guestSessionAllowed)
      return yield* Effect.fail(
        fail(
          "invalid_response",
          "Temporary sessions only requires guest sessions to be allowed.",
        ),
      );

    const settings: AsmSharedIpadSettings = supplied;

    if (
      settings.maximumUsers !== null &&
      (!Number.isInteger(settings.maximumUsers) ||
        settings.maximumUsers < SHARED_IPAD_LIMITS.maximumUsers.min ||
        settings.maximumUsers > SHARED_IPAD_LIMITS.maximumUsers.max)
    )
      return yield* Effect.fail(
        fail(
          "invalid_response",
          `Maximum users must be a whole number between ${SHARED_IPAD_LIMITS.maximumUsers.min} and ${SHARED_IPAD_LIMITS.maximumUsers.max}.`,
        ),
      );

    if (
      settings.temporarySessionTimeoutSeconds !== null &&
      (!Number.isInteger(settings.temporarySessionTimeoutSeconds) ||
        settings.temporarySessionTimeoutSeconds <
          SHARED_IPAD_LIMITS.temporarySessionTimeoutSeconds.min ||
        settings.temporarySessionTimeoutSeconds >
          SHARED_IPAD_LIMITS.temporarySessionTimeoutSeconds.max)
    )
      return yield* Effect.fail(
        fail(
          "invalid_response",
          `Temporary session timeout must be between ${SHARED_IPAD_LIMITS.temporarySessionTimeoutSeconds.min} and ${SHARED_IPAD_LIMITS.temporarySessionTimeoutSeconds.max} seconds.`,
        ),
      );

    return settings;
  });

export type AppleSchoolManagerInfo = {
  readonly configured: boolean;
  readonly status: AsmTenantRecord["status"];
  readonly apiConfigured: boolean;
  readonly apiCredentialExpiresAt: string | null;
  readonly appleOrgId: string | null;
  readonly appleOrgName: string | null;
  readonly mdmServerId: string | null;
  readonly profileUuid: string | null;
  /** Stable ADE enrollment URL; shared with the ABM endpoint. */
  readonly enrollmentUrl: string | null;
  readonly lastSyncedAt: string | null;
  readonly lastError: string | null;
  readonly deviceCount: number;
  readonly assignedCount: number;
  readonly rosterConfigured: boolean;
  readonly rosterStatus: AsmTenantRecord["rosterStatus"];
  readonly rosterOrgId: string | null;
  readonly rosterOrgName: string | null;
  readonly rosterLastSyncedAt: string | null;
  readonly rosterLastAttemptedAt: string | null;
  readonly rosterLastError: string | null;
  readonly rosterCounts: AsmRosterCounts | null;
  readonly educationEnabled: boolean;
  readonly sharedIpadSettings: AsmSharedIpadSettings | null;
  readonly createdAt: string | null;
  readonly updatedAt: string | null;
};

export const loadAppleSchoolManager = (
  store: AsmStore,
  organizationId: string,
): Effect.Effect<AsmTenantRecord | undefined, unknown> => store.loadTenant(organizationId);

export const appleSchoolManagerInfo = (
  store: AsmStore,
  organizationId: string,
  origin?: string,
): Effect.Effect<AppleSchoolManagerInfo, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const row = yield* store.loadTenant(organizationId);
    const devices = yield* store.listDevices(organizationId);

    return {
      configured: Boolean(row?.encryptedApiCredential || row?.encryptedRosterCredential),
      status: row?.status ?? "unconfigured",
      apiConfigured: Boolean(row?.encryptedApiCredential),
      apiCredentialExpiresAt: iso(row?.apiCredentialExpiresAt ?? null),
      appleOrgId: row?.appleOrgId ?? null,
      appleOrgName: row?.appleOrgName ?? null,
      mdmServerId: row?.mdmServerId ?? null,
      profileUuid: row?.profileUuid ?? null,
      enrollmentUrl: origin ? `${origin.replace(/\/+$/, "")}/api/v1/abm/ade/enroll` : null,
      lastSyncedAt: iso(row?.lastSyncedAt ?? null),
      lastError: row?.lastError ?? null,
      deviceCount: devices.length,
      assignedCount: devices.filter(
        (device) => device.enrollmentState === "ASSIGNED" && device.profileStatus !== "removed",
      ).length,
      rosterConfigured: Boolean(row?.encryptedRosterCredential),
      rosterStatus: row?.rosterStatus ?? "unconfigured",
      rosterOrgId: row?.rosterOrgId ?? null,
      rosterOrgName: row?.rosterOrgName ?? null,
      rosterLastSyncedAt: iso(row?.rosterLastSyncedAt ?? null),
      rosterLastAttemptedAt: iso(row?.rosterLastAttemptedAt ?? null),
      rosterLastError: row?.rosterLastError ?? null,
      rosterCounts: row?.rosterLastCounts ?? null,
      educationEnabled: row?.educationEnabled ?? false,
      sharedIpadSettings: row?.sharedIpadSettings ?? null,
      createdAt: iso(row?.createdAt ?? null),
      updatedAt: iso(row?.updatedAt ?? null),
    };
  }).pipe(mapAppleError);

const writeTenant = (
  store: AsmStore,
  organizationId: string,
  patch: AsmTenantPatch,
  existing: AsmTenantRecord | undefined,
) => (existing ? store.updateTenant(organizationId, patch) : store.insertTenant(organizationId, patch));

/**
 * Persist the ASM API account and validate it immediately by exchanging a
 * client assertion. A stored but rejected key is reported as an error state
 * instead of pretending later sync will work.
 */
export const saveAsmApiCredential = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly upload: AsmApiTokenUpload;
  readonly config?: AppleApiConfig;
}): Effect.Effect<AppleSchoolManagerInfo, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to store Apple School Manager credentials."),
      );

    const credential = yield* parseAsmApiCredential(input.upload);

    const sealed = yield* Effect.tryPromise({
      try: () => sealAsmCredential(input.authSecret!, credential),
      catch: (cause) => fail("upstream", "Could not seal the Apple School Manager credential.", cause),
    });

    const existing = yield* input.store.loadTenant(input.organizationId);
    const profileUuid = existing?.profileUuid ?? crypto.randomUUID();

    const appleOrgId = credential.orgId ?? existing?.appleOrgId ?? null;
    const appleOrgName = credential.orgName ?? existing?.appleOrgName ?? null;

    yield* writeTenant(
      input.store,
      input.organizationId,
      {
        encryptedApiCredential: sealed,
        apiCredentialExpiresAt: credential.expiresAt ?? null,
        appleOrgId,
        appleOrgName,
        profileUuid,
        status: "active",
        lastError: null,
        updatedAt: now(),
      },
      existing,
    );

    const client = createAbmClient(input.config, "school.api");
    const validation = yield* client.exchangeAccessToken(toAbmCredential(credential)).pipe(
      Effect.result,
    );

    if (Predicate.isTagged(validation, "Failure")) {
      yield* input.store.updateTenant(input.organizationId, {
        status: "error",
        lastError: describeAsmError(validation.failure.message),
        updatedAt: now(),
      });

      return yield* Effect.fail(validation.failure);
    }

    yield* input.store.updateTenant(input.organizationId, {
      status: "active",
      lastError: null,
      updatedAt: now(),
    });

    return yield* appleSchoolManagerInfo(input.store, input.organizationId);
  }).pipe(mapAppleError);

const toAbmCredential = (credential: AsmApiCredential) => ({
  ...credential,
  kind: "abm_api" as const,
});

/**
 * Persist the Roster API grant and validate it by resolving the ASM
 * organization. Users/classes are not fetched here: validation must not write
 * directory rows before an administrator asks for a sync.
 */
export const saveAsmRosterCredential = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly upload: AsmRosterTokenUpload;
  readonly config?: AppleApiConfig;
}): Effect.Effect<AppleSchoolManagerInfo, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to store Apple School Manager credentials."),
      );

    const credential = yield* parseAsmRosterCredential(input.upload);

    const sealed = yield* Effect.tryPromise({
      try: () => sealAsmCredential(input.authSecret!, credential),
      catch: (cause) => fail("upstream", "Could not seal the Roster API credential.", cause),
    });

    const existing = yield* input.store.loadTenant(input.organizationId);

    yield* writeTenant(
      input.store,
      input.organizationId,
      {
        encryptedRosterCredential: sealed,
        rosterStatus: "active",
        rosterOrgId: credential.orgId ?? existing?.rosterOrgId ?? null,
        rosterOrgName: credential.orgName ?? existing?.rosterOrgName ?? null,
        rosterLastError: null,
        updatedAt: now(),
      },
      existing,
    );

    const validation = yield* Effect.gen(function* () {
      const token = yield* refreshAsmRosterAccessToken(credential, input.config);
      return yield* getAsmRosterOrganization(token.accessToken, input.config);
    }).pipe(Effect.result);

    if (Predicate.isTagged(validation, "Failure")) {
      yield* input.store.updateTenant(input.organizationId, {
        rosterStatus: "error",
        rosterLastError: describeAsmError(validation.failure.message),
        updatedAt: now(),
      });

      return yield* Effect.fail(validation.failure);
    }

    if (existing?.appleOrgId && existing.appleOrgId !== validation.success.id) {
      const mismatch = fail(
        "conflict",
        "The Roster API grant belongs to a different Apple organization than this tenant's ASM API account. Connect the matching school organization.",
      );

      yield* input.store.updateTenant(input.organizationId, {
        rosterStatus: "error",
        rosterLastError: mismatch.message,
        updatedAt: now(),
      });

      return yield* Effect.fail(mismatch);
    }

    yield* input.store.updateTenant(input.organizationId, {
      rosterStatus: "active",
      rosterOrgId: validation.success.id,
      rosterOrgName: validation.success.name ?? existing?.rosterOrgName ?? null,
      rosterLastError: null,
      updatedAt: now(),
    });

    return yield* appleSchoolManagerInfo(input.store, input.organizationId);
  }).pipe(mapAppleError);

export const clearAsmApiCredential = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
}): Effect.Effect<void, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return;

    // Keep the row even when this was the last credential. The education
    // flag must turn off so the next device check-in can remove the guest
    // restriction; deleting the row would strand it on every iPad.
    const lastCredential = !row.encryptedRosterCredential;

    yield* input.store.updateTenant(input.organizationId, {
      encryptedApiCredential: null,
      apiCredentialExpiresAt: null,
      appleOrgId: null,
      appleOrgName: null,
      mdmServerId: null,
      profileUuid: null,
      status: "unconfigured",
      lastError: null,
      lastSyncedAt: null,
      ...(lastCredential ? { educationEnabled: false } : {}),
      updatedAt: now(),
    });
  }).pipe(mapAppleError);

export const clearAsmRosterCredential = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
}): Effect.Effect<void, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return;

    const lastCredential = !row.encryptedApiCredential;

    yield* input.store.updateTenant(input.organizationId, {
      encryptedRosterCredential: null,
      rosterAccessTokenExpiresAt: null,
      rosterOrgId: null,
      rosterOrgName: null,
      rosterStatus: "unconfigured",
      rosterLastSyncedAt: null,
      rosterLastAttemptedAt: null,
      rosterLastError: null,
      rosterLastCounts: null,
      ...(lastCredential ? { educationEnabled: false } : {}),
      updatedAt: now(),
    });
  }).pipe(mapAppleError);

export const updateAsmEducationSettings = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
  readonly enabled: boolean;
  readonly sharedIpad?: Partial<AsmSharedIpadSettings>;
}): Effect.Effect<AppleSchoolManagerInfo, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    const settings =
      input.sharedIpad === undefined
        ? undefined
        : yield* validateAsmSharedIpadSettings(input.sharedIpad);

    yield* input.store.updateTenant(input.organizationId, {
      educationEnabled: input.enabled,
      ...(settings === undefined ? {} : { sharedIpadSettings: settings }),
      updatedAt: now(),
    });

    return yield* appleSchoolManagerInfo(input.store, input.organizationId);
  }).pipe(mapAppleError);

const needApiCredential = (row: AsmTenantRecord | undefined) =>
  row?.encryptedApiCredential
    ? undefined
    : fail(
        "not_configured",
        "Apple School Manager has no API account. Upload an ASM API key with the school API scope.",
      );

const needAuthSecret = (authSecret: string | undefined) =>
  authSecret
    ? undefined
    : fail(
        "not_configured",
        "AUTH_SECRET is required to decrypt the Apple School Manager credential.",
      );

const openApiCredential = (
  authSecret: string | undefined,
  row: AsmTenantRecord,
): Effect.Effect<AsmApiCredential, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const missingSecret = needAuthSecret(authSecret);
    if (missingSecret) return yield* Effect.fail(missingSecret);

    const missingCredential = needApiCredential(row);
    if (missingCredential) return yield* Effect.fail(missingCredential);

    return yield* openAsmApiCredential(authSecret!, row.encryptedApiCredential!);
  });

export const syncAsmDevices = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: AppleApiConfig;
}): Effect.Effect<
  {
    readonly devices: number;
    readonly assigned: number;
    readonly unassigned: number;
    readonly removed: number;
    readonly lastSyncedAt: string;
  },
  AppleBusinessManagerError
> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    const credential = yield* openApiCredential(input.authSecret, row);
    const client = createAbmClient(input.config, "school.api");
    const token = yield* client.exchangeAccessToken(toAbmCredential(credential));

    const remote = yield* client.listOrgDevices(token.accessToken);
    const local = yield* input.store.listDevices(input.organizationId);

    const localBySerial = new Map(local.map((device) => [device.serial, device]));
    const remoteSerials = new Set(remote.map((device) => device.serialNumber));

    const deviceIds = yield* input.store.deviceIdsBySerial(
      input.organizationId,
      remote.map((device) => device.serialNumber),
    );

    let assigned = 0;
    let unassigned = 0;

    for (const device of remote) {
      const existing = localBySerial.get(device.serialNumber);
      const isAssigned = device.status === "ASSIGNED";

      if (isAssigned) assigned++;
      else unassigned++;

      const patch: AsmDevicePatch = {
        asmDeviceId: device.id,
        model: device.model ?? null,
        deviceFamily: device.productFamily ?? null,
        os: device.productFamily ? (OS_FAMILY.get(device.productFamily) ?? null) : null,
        profileStatus: isAssigned ? "assigned" : "unassigned",
        enrollmentState: isAssigned ? "ASSIGNED" : "UNASSIGNED",
        assignedProfileUuid: isAssigned ? (existing?.assignedProfileUuid ?? row.profileUuid) : null,
        assignedServerId: isAssigned ? (existing?.assignedServerId ?? null) : null,
        deviceId: deviceIds.get(device.serialNumber) ?? existing?.deviceId ?? null,
        lastSeenAt: parseAppleDate(device.updatedDateTime) ?? now(),
        raw: device.raw,
        updatedAt: now(),
      };

      if (existing) {
        yield* input.store.updateDevice(input.organizationId, device.serialNumber, patch);
      } else {
        yield* input.store.insertDevice(input.organizationId, {
          serial: device.serialNumber,
          createdAt: now(),
          ...patch,
        });
      }
    }

    let removed = 0;

    for (const device of local) {
      if (remoteSerials.has(device.serial) || device.enrollmentState === "REMOVED") continue;
      removed++;
      yield* input.store.updateDevice(input.organizationId, device.serial, {
        profileStatus: "removed",
        enrollmentState: "REMOVED",
        assignedProfileUuid: null,
        updatedAt: now(),
      });
    }

    const syncedAt = now();
    yield* input.store.updateTenant(input.organizationId, {
      status: "active",
      lastSyncedAt: syncedAt,
      lastError: null,
      updatedAt: syncedAt,
    });

    return {
      devices: remote.length,
      assigned,
      unassigned,
      removed,
      lastSyncedAt: syncedAt.toISOString(),
    };
  }).pipe(
    Effect.catch((error) =>
      Effect.gen(function* () {
        yield* input.store
          .updateTenant(input.organizationId, {
            status: "error",
            lastError: describeAsmError(
              error instanceof AppleBusinessManagerError ? error.message : error,
            ),
            updatedAt: now(),
          })
          .pipe(Effect.catch(() => Effect.void));

        return yield* Effect.fail(error);
      }),
    ),
    mapAppleError,
  );

const ensureMdmServer = (
  client: ReturnType<typeof createAbmClient>,
  accessToken: string,
  input: {
    readonly existingId: string | null;
    readonly serverName: string;
    readonly certificatePem?: string;
  },
): Effect.Effect<string, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    if (input.existingId) return input.existingId;

    const servers = yield* client.listMdmServers(accessToken);
    const match = servers.find((server) => server.serverName === input.serverName);

    if (match) return match.id;

    if (!input.certificatePem)
      return yield* Effect.fail(
        fail(
          "not_configured",
          "An Apple push certificate is required to create the ASM device management service. Upload APNs first.",
        ),
      );

    const created = yield* client.createMdmServer(accessToken, {
      serverName: input.serverName,
      certificatePem: input.certificatePem,
    });

    return created.id;
  });

export const assignAsmDevice = (input: {
  readonly store: AsmStore;
  readonly organizationId: string;
  readonly serial: string;
  readonly authSecret?: string;
  readonly config?: AppleApiConfig;
  readonly serverName: string;
  readonly certificatePem?: string;
}): Effect.Effect<
  { readonly serial: string; readonly mdmServerId: string; readonly activityId?: string },
  AppleBusinessManagerError
> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    const credential = yield* openApiCredential(input.authSecret, row);
    const device = yield* input.store.findDevice(input.organizationId, input.serial);

    if (!device)
      return yield* Effect.fail(
        fail(
          "not_found",
          "This serial is not in the tenant's ASM inventory. Run an ASM device sync first.",
        ),
      );

    if (device.enrollmentState === "REMOVED")
      return yield* Effect.fail(
        fail("conflict", "Apple has removed this device from the school organization."),
      );

    const client = createAbmClient(input.config, "school.api");

    const result = yield* Effect.gen(function* () {
      const token = yield* client.exchangeAccessToken(toAbmCredential(credential));

      const serverInput = {
        existingId: row.mdmServerId,
        serverName: input.serverName,
        ...(input.certificatePem ? { certificatePem: input.certificatePem } : {}),
      };

      const mdmServerId = yield* ensureMdmServer(client, token.accessToken, serverInput);

      const activity = yield* client.assignDevices(token.accessToken, {
        mdmServerId,
        deviceIds: [device.asmDeviceId ?? device.serial],
      });

      return { mdmServerId, activity };
    });

    const profileUuid = row.profileUuid ?? crypto.randomUUID();

    yield* input.store.updateTenant(input.organizationId, {
      mdmServerId: result.mdmServerId,
      profileUuid,
      updatedAt: now(),
    });
    yield* input.store.updateDevice(input.organizationId, input.serial, {
      enrollmentState: "ASSIGNED",
      profileStatus: "assigned",
      assignedServerId: result.mdmServerId,
      assignedProfileUuid: profileUuid,
      updatedAt: now(),
    });

    return {
      serial: input.serial,
      mdmServerId: result.mdmServerId,
      ...(result.activity.activityId ? { activityId: result.activity.activityId } : {}),
    };
  }).pipe(mapAppleError);

/** What the host does with a fetched roster (directory sync, channel binding). */
export type AsmRosterApplyResult = {
  readonly users: number;
  readonly classes: number;
  readonly changedUsers?: number;
  readonly boundChannels?: number;
};

/**
 * Fetch the ASM roster and hand the normalised snapshot to the host.
 *
 * The host owns the tenant directory, so this module never imports Drizzle or
 * the `user` table. Apple's listing is authoritative: the host disables people
 * and removes classes that Apple no longer returns.
 */
export const syncAsmRoster = <E>(input: {
  readonly store: AsmStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: AppleApiConfig;
  readonly apply: (
    organizationId: string,
    mapping: AsmRosterMapping,
    snapshot: AsmRosterSnapshot,
  ) => Effect.Effect<AsmRosterApplyResult, E>;
}): Effect.Effect<
  {
    readonly users: number;
    readonly classes: number;
    readonly changedUsers: number;
    readonly boundChannels: number;
    readonly lastSyncedAt: string;
    readonly duplicates: number;
    readonly skipped: number;
  },
  AppleBusinessManagerError
> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    const missingSecret = needAuthSecret(input.authSecret);
    if (missingSecret) return yield* Effect.fail(missingSecret);

    if (!row.encryptedRosterCredential)
      return yield* Effect.fail(
        fail(
          "not_configured",
          "The Apple School Manager Roster API is not connected. Authorize the Mattrax app in Apple School Manager and upload its refresh token.",
        ),
      );

    const credential: AsmRosterCredential = yield* openAsmRosterCredential(
      input.authSecret!,
      row.encryptedRosterCredential,
    );

    const attemptedAt = now();
    yield* input.store.updateTenant(input.organizationId, {
      rosterLastAttemptedAt: attemptedAt,
      updatedAt: attemptedAt,
    });

    const run = Effect.gen(function* () {
      const token = yield* refreshAsmRosterAccessToken(credential, input.config);
      const organization = yield* getAsmRosterOrganization(token.accessToken, input.config);

      if (row.appleOrgId && row.appleOrgId !== organization.id)
        return yield* Effect.fail(
          fail(
            "conflict",
            "The Roster API grant belongs to a different Apple organization than this tenant's ASM API account. Re-connect the matching school organization.",
          ),
        );

      const users = yield* listAsmRosterUsers(token.accessToken, input.config);
      const classes = yield* listAsmRosterClasses(token.accessToken, input.config);

      const snapshot: AsmRosterSnapshot = { users, classes };
      const mapping = mapAsmRoster(snapshot);
      const applied = yield* input.apply(input.organizationId, mapping, snapshot);
      const syncedAt = now();

      yield* input.store.updateTenant(input.organizationId, {
        rosterStatus: "active",
        rosterOrgId: organization.id,
        rosterOrgName: organization.name ?? row.rosterOrgName ?? null,
        rosterAccessTokenExpiresAt: token.expiresAt,
        rosterLastSyncedAt: syncedAt,
        rosterLastError: null,
        rosterLastCounts: { users: mapping.users.length, classes: mapping.classes.length },
        updatedAt: syncedAt,
      });

      return {
        ...applied,
        changedUsers: applied.changedUsers ?? 0,
        boundChannels: applied.boundChannels ?? 0,
        lastSyncedAt: syncedAt.toISOString(),
        duplicates: mapping.duplicates,
        skipped: mapping.skipped,
      };
    });

    return yield* run.pipe(
      Effect.catch((error) =>
        Effect.gen(function* () {
          yield* input.store
            .updateTenant(input.organizationId, {
              rosterStatus: "error",
              rosterLastError: describeAsmError(
                error instanceof AppleBusinessManagerError ? error.message : error,
              ),
              updatedAt: now(),
            })
            .pipe(Effect.catch(() => Effect.void));

          return yield* Effect.fail(error);
        }),
      ),
    );
  }).pipe(mapAppleError);
