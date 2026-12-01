import { Schema } from "effect";

/**
 * Fields come back as `null` when Entra has no value for them, so wire schemas
 * accept `null` and the mappers below normalise it to `undefined`.
 */
const optionalString = Schema.optional(Schema.NullOr(Schema.String));

const optionalBoolean = Schema.optional(Schema.NullOr(Schema.Boolean));

const RemovedReason = Schema.Struct({
  reason: Schema.optional(Schema.NullOr(Schema.String)),
});

type RemovedReason = typeof RemovedReason.Type;

const GraphUserWire = Schema.Struct({
  id: Schema.String,
  displayName: optionalString,
  mail: optionalString,
  userPrincipalName: optionalString,
  accountEnabled: optionalBoolean,
  givenName: optionalString,
  surname: optionalString,
  userType: optionalString,
  "@removed": Schema.optional(RemovedReason),
});

/** A user returned by `/users/delta`. */
export type GraphUser = {
  readonly id: string;
  readonly displayName?: string;
  readonly mail?: string;
  readonly userPrincipalName?: string;
  readonly accountEnabled?: boolean;
  readonly givenName?: string;
  readonly surname?: string;
  readonly userType?: string;
  /** Present when the user was removed from (or changed in) the directory. */
  readonly removed?: boolean;
};

export function graphUserFromWire(user: typeof GraphUserWire.Type): GraphUser {
  const reason: RemovedReason | undefined = user["@removed"];

  return {
    id: user.id,
    displayName: user.displayName ?? undefined,
    mail: user.mail ?? undefined,
    userPrincipalName: user.userPrincipalName ?? undefined,
    accountEnabled: user.accountEnabled ?? undefined,
    givenName: user.givenName ?? undefined,
    surname: user.surname ?? undefined,
    userType: user.userType ?? undefined,
    removed: reason === undefined ? undefined : true,
  };
}

const GraphGroupMemberWire = Schema.Struct({
  id: Schema.String,
  "@odata.type": Schema.optional(Schema.NullOr(Schema.String)),
  "@removed": Schema.optional(RemovedReason),
});

/** A membership change returned inside a group's `members@delta`. */
export type GraphGroupMember = {
  readonly id: string;
  /** Graph object type without the `#microsoft.graph.` prefix, e.g. `user`. */
  readonly type: string;
  /** Present when the member was removed from the group. */
  readonly removed?: boolean;
};

function memberType(type: string | null | undefined): string {
  if (!type) return "unknown";

  return type.replace(/^#microsoft\.graph\./, "");
}

export function graphGroupMemberFromWire(
  member: typeof GraphGroupMemberWire.Type,
): GraphGroupMember {
  return {
    id: member.id,
    type: memberType(member["@odata.type"]),
    removed: member["@removed"] === undefined ? undefined : true,
  };
}

const GraphGroupWire = Schema.Struct({
  id: Schema.String,
  displayName: Schema.optional(Schema.NullOr(Schema.String)),
  description: Schema.optional(Schema.NullOr(Schema.String)),
  "members@delta": Schema.optional(Schema.NullOr(Schema.Array(GraphGroupMemberWire))),
  "@removed": Schema.optional(RemovedReason),
});

/** A group returned by `/groups/delta`. */
export type GraphGroup = {
  readonly id: string;
  readonly displayName: string;
  readonly description?: string;
  readonly members?: ReadonlyArray<GraphGroupMember>;
  /** Present when the group was removed from (or changed in) the directory. */
  readonly removed?: boolean;
};

export function graphGroupFromWire(group: typeof GraphGroupWire.Type): GraphGroup {
  const members = group["members@delta"];

  return {
    id: group.id,
    displayName: group.displayName ?? "",
    description: group.description ?? undefined,
    members:
      members === undefined || members === null ? undefined : members.map(graphGroupMemberFromWire),
    removed: group["@removed"] === undefined ? undefined : true,
  };
}

/**
 * Windows LAPS credential backed up to Microsoft Entra ID.
 *
 * `passwordBase64` decodes to UTF-16LE, which is what Windows returns for the
 * local administrator password. The field is never logged.
 */
export const GraphDeviceLocalCredentialSchema = Schema.Struct({
  accountName: Schema.optional(Schema.NullOr(Schema.String)),
  accountSid: Schema.optional(Schema.NullOr(Schema.String)),
  backupDateTime: Schema.optional(Schema.NullOr(Schema.String)),
  passwordBase64: Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphDeviceLocalCredential = typeof GraphDeviceLocalCredentialSchema.Type;

export const GraphDeviceLocalCredentialInfoSchema = Schema.Struct({
  id: Schema.String,
  deviceName: Schema.optional(Schema.NullOr(Schema.String)),
  lastBackupDateTime: Schema.optional(Schema.NullOr(Schema.String)),
  refreshDateTime: Schema.optional(Schema.NullOr(Schema.String)),
  credentials: Schema.optional(Schema.Array(GraphDeviceLocalCredentialSchema)),
});

export type GraphDeviceLocalCredentialInfo = typeof GraphDeviceLocalCredentialInfoSchema.Type;

/**
 * A BitLocker recovery key backed up to Microsoft Entra ID. The list endpoint
 * omits `key`; it is only returned by a `$select=key` get, which also writes
 * an Entra audit record.
 */
export const GraphBitlockerRecoveryKeySchema = Schema.Struct({
  id: Schema.String,
  deviceId: Schema.optional(Schema.NullOr(Schema.String)),
  createdDateTime: Schema.optional(Schema.NullOr(Schema.String)),
  volumeType: Schema.optional(Schema.NullOr(Schema.Union([Schema.String, Schema.Number]))),
  key: Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphBitlockerRecoveryKey = typeof GraphBitlockerRecoveryKeySchema.Type;

export const GraphBitlockerRecoveryKeyListResponse = Schema.Struct({
  value: Schema.optional(Schema.Array(GraphBitlockerRecoveryKeySchema)),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphBitlockerRecoveryKeyListResponse =
  typeof GraphBitlockerRecoveryKeyListResponse.Type;

/** A domain owned by the Entra tenant. */
export const GraphDomainSchema = Schema.Struct({
  id: Schema.String,
  isVerified: Schema.Boolean,
  isDefault: Schema.Boolean,
  isInitial: Schema.Boolean,
});

export type GraphDomain = typeof GraphDomainSchema.Type;

export const GraphUserDeltaResponse = Schema.Struct({
  value: Schema.Array(GraphUserWire),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
  "@odata.deltaLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphUserDeltaResponse = typeof GraphUserDeltaResponse.Type;

export const GraphGroupDeltaResponse = Schema.Struct({
  value: Schema.Array(GraphGroupWire),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
  "@odata.deltaLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphGroupDeltaResponse = typeof GraphGroupDeltaResponse.Type;

export const GraphDomainsResponse = Schema.Struct({
  value: Schema.Array(GraphDomainSchema),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphDomainsResponse = typeof GraphDomainsResponse.Type;

export const GraphServicePrincipalsResponse = Schema.Struct({
  value: Schema.Array(Schema.Struct({ id: Schema.String })),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphServicePrincipalsResponse = typeof GraphServicePrincipalsResponse.Type;

export const GraphOAuth2PermissionGrantsResponse = Schema.Struct({
  value: Schema.Array(
    Schema.Struct({
      id: Schema.String,
      clientId: Schema.optional(Schema.NullOr(Schema.String)),
    }),
  ),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphOAuth2PermissionGrantsResponse = typeof GraphOAuth2PermissionGrantsResponse.Type;

/**
 * One page of a Graph delta query. Pass `nextLink` back into the same delta
 * method until it is `null`; persist `deltaLink` for the next sync.
 */
export type GraphDeltaPage<T> = {
  readonly items: ReadonlyArray<T>;
  readonly nextLink: string | null;
  readonly deltaLink: string | null;
};

/** One page of a plain (non-delta) Graph collection. */
export type GraphPage<T> = {
  readonly items: ReadonlyArray<T>;
  readonly nextLink: string | null;
};

/** Normalised Autopilot deployment-profile assignment state. */
export type GraphAutopilotProfileStatus =
  | "unknown"
  | "assigned"
  | "applying"
  | "succeeded"
  | "failed";

/** Normalised Autopilot device enrollment state. */
export type GraphAutopilotEnrollmentState =
  | "unknown"
  | "notEnrolled"
  | "enrolled"
  | "pendingReset"
  | "failed"
  | "blocked";

const AutopilotDeviceWire = Schema.Struct({
  id: Schema.NonEmptyString,
  serialNumber: optionalString,
  hardwareIdentifier: optionalString,
  groupTag: optionalString,
  model: optionalString,
  manufacturer: optionalString,
  /** Current Graph name; older responses use `azureActiveDirectoryDeviceId`. */
  azureADDeviceId: optionalString,
  azureActiveDirectoryDeviceId: optionalString,
  managedDeviceId: optionalString,
  displayName: optionalString,
  enrollmentState: optionalString,
  deploymentProfileAssignmentStatus: optionalString,
  deploymentProfileAssignmentDetailedStatus: optionalString,
  deploymentProfileAssignedDateTime: optionalString,
  lastContactedDateTime: optionalString,
  purchaseOrderIdentifier: optionalString,
  resourceName: optionalString,
  systemFamily: optionalString,
  skuNumber: optionalString,
});

type AutopilotDeviceWire = typeof AutopilotDeviceWire.Type;

/** A Windows Autopilot device identity returned by Microsoft Graph. */
export type GraphAutopilotDevice = {
  readonly id: string;
  readonly serialNumber?: string;
  /** Base64 hardware hash, when Graph returns it (list responses omit it). */
  readonly hardwareHash?: string;
  readonly groupTag?: string;
  readonly model?: string;
  readonly manufacturer?: string;
  readonly azureAdDeviceId?: string;
  readonly managedDeviceId?: string;
  readonly displayName?: string;
  readonly enrollmentState: GraphAutopilotEnrollmentState;
  readonly profileStatus: GraphAutopilotProfileStatus;
  readonly profileStatusDetail?: string;
  readonly profileAssignedAt?: string;
  readonly lastContactedAt?: string;
  readonly purchaseOrderIdentifier?: string;
  readonly resourceName?: string;
  readonly systemFamily?: string;
  readonly skuNumber?: string;
};

function normalizeProfileStatus(value: string | null | undefined): GraphAutopilotProfileStatus {
  switch (value?.trim().toLowerCase()) {
    case "assignedinsync":
      return "assigned";
    case "assignednotinsync":
      return "applying";
    case "assignedunprocessed":
      return "assigned";
    case "succeeded":
      return "succeeded";
    case "failed":
      return "failed";
    case "unknown":
      return "unknown";
    default:
      return value?.trim() ? "unknown" : "unknown";
  }
}

function normalizeEnrollmentState(value: string | null | undefined): GraphAutopilotEnrollmentState {
  switch (value?.trim().toLowerCase()) {
    case "enrolled":
      return "enrolled";
    case "pendingreset":
      return "pendingReset";
    case "failed":
      return "failed";
    case "blocked":
      return "blocked";
    case "notcontacted":
    case "notenrolled":
      return "notEnrolled";
    case "unknown":
    default:
      return value?.trim() ? "unknown" : "unknown";
  }
}

export function graphAutopilotDeviceFromWire(
  device: typeof AutopilotDeviceWire.Type,
): GraphAutopilotDevice {
  return {
    id: device.id,
    serialNumber: device.serialNumber ?? undefined,
    hardwareHash: device.hardwareIdentifier ?? undefined,
    groupTag: device.groupTag ?? undefined,
    model: device.model ?? undefined,
    manufacturer: device.manufacturer ?? undefined,
    azureAdDeviceId: device.azureADDeviceId ?? device.azureActiveDirectoryDeviceId ?? undefined,
    managedDeviceId: device.managedDeviceId ?? undefined,
    displayName: device.displayName ?? undefined,
    enrollmentState: normalizeEnrollmentState(device.enrollmentState),
    profileStatus: normalizeProfileStatus(device.deploymentProfileAssignmentStatus),
    profileStatusDetail: device.deploymentProfileAssignmentDetailedStatus ?? undefined,
    profileAssignedAt: device.deploymentProfileAssignedDateTime ?? undefined,
    lastContactedAt: device.lastContactedDateTime ?? undefined,
    purchaseOrderIdentifier: device.purchaseOrderIdentifier ?? undefined,
    resourceName: device.resourceName ?? undefined,
    systemFamily: device.systemFamily ?? undefined,
    skuNumber: device.skuNumber ?? undefined,
  };
}

const AutopilotProfileWire = Schema.Struct({
  id: Schema.NonEmptyString,
  displayName: optionalString,
  description: optionalString,
  deploymentMode: optionalString,
  joinType: optionalString,
  deviceNameTemplate: optionalString,
  locale: optionalString,
  language: optionalString,
  enableWhiteGlove: optionalBoolean,
  lastModifiedDateTime: optionalString,
  createdDateTime: optionalString,
});

type AutopilotProfileWire = typeof AutopilotProfileWire.Type;

/** A Windows Autopilot deployment profile returned by Microsoft Graph. */
export type GraphAutopilotProfile = {
  readonly id: string;
  readonly displayName: string;
  readonly description?: string;
  readonly deploymentMode?: string;
  readonly joinType?: string;
  readonly deviceNameTemplate?: string;
  readonly locale?: string;
  readonly enableDevicePreparation: boolean;
  readonly lastModifiedAt?: string;
  readonly createdAt?: string;
};

export function graphAutopilotProfileFromWire(
  profile: typeof AutopilotProfileWire.Type,
): GraphAutopilotProfile {
  return {
    id: profile.id,
    displayName: profile.displayName ?? "",
    description: profile.description ?? undefined,
    deploymentMode: profile.deploymentMode ?? undefined,
    joinType: profile.joinType ?? undefined,
    deviceNameTemplate: profile.deviceNameTemplate ?? undefined,
    locale: profile.locale ?? profile.language ?? undefined,
    enableDevicePreparation: profile.enableWhiteGlove ?? false,
    lastModifiedAt: profile.lastModifiedDateTime ?? undefined,
    createdAt: profile.createdDateTime ?? undefined,
  };
}

export const GraphAutopilotDevicesResponse = Schema.Struct({
  value: Schema.Array(AutopilotDeviceWire),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphAutopilotDevicesResponse = typeof GraphAutopilotDevicesResponse.Type;

export const GraphAutopilotDeviceResponse = AutopilotDeviceWire;

export const GraphAutopilotProfilesResponse = Schema.Struct({
  value: Schema.Array(AutopilotProfileWire),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});

export type GraphAutopilotProfilesResponse = typeof GraphAutopilotProfilesResponse.Type;

export const GraphAutopilotProfileResponse = AutopilotProfileWire;

/**
 * Graph's import endpoint returns the created imported identity, but some
 * tenant configurations wrap it in a collection. Accept both shapes.
 */
export const GraphAutopilotImportResponse = Schema.Union([
  Schema.Struct({ value: Schema.Array(AutopilotDeviceWire) }),
  AutopilotDeviceWire,
]);

export type GraphAutopilotImportResponse = typeof GraphAutopilotImportResponse.Type;

export function importedAutopilotDevices(
  response: GraphAutopilotImportResponse,
): ReadonlyArray<GraphAutopilotDevice> {
  if ("value" in response) return response.value.map(graphAutopilotDeviceFromWire);

  return [graphAutopilotDeviceFromWire(response)];
}

const GraphEntraDeviceWire = Schema.Struct({
  id: Schema.String,
  deviceId: optionalString,
  displayName: optionalString,
  operatingSystem: optionalString,
  operatingSystemVersion: optionalString,
  isCompliant: optionalBoolean,
  isManaged: optionalBoolean,
  accountEnabled: optionalBoolean,
  trustType: optionalString,
  registrationDateTime: optionalString,
});

/** An Entra ID device object (the directory object, not an Intune managedDevice). */
export type GraphEntraDevice = {
  readonly id: string;
  /** Azure AD device id; device policy can match this to a Windows AADDeviceID. */
  readonly deviceId?: string;
  readonly displayName?: string;
  readonly operatingSystem?: string;
  readonly operatingSystemVersion?: string;
  readonly isCompliant?: boolean;
  readonly isManaged?: boolean;
  readonly accountEnabled?: boolean;
  readonly trustType?: string;
  readonly registrationDateTime?: string;
};

export function graphEntraDeviceFromWire(
  device: typeof GraphEntraDeviceWire.Type,
): GraphEntraDevice {
  return {
    id: device.id,
    deviceId: device.deviceId ?? undefined,
    displayName: device.displayName ?? undefined,
    operatingSystem: device.operatingSystem ?? undefined,
    operatingSystemVersion: device.operatingSystemVersion ?? undefined,
    isCompliant: device.isCompliant ?? undefined,
    isManaged: device.isManaged ?? undefined,
    accountEnabled: device.accountEnabled ?? undefined,
    trustType: device.trustType ?? undefined,
    registrationDateTime: device.registrationDateTime ?? undefined,
  };
}

export const GraphEntraDevicesResponse = Schema.Struct({
  value: Schema.Array(GraphEntraDeviceWire),
  "@odata.nextLink": Schema.optional(Schema.NullOr(Schema.String)),
});
