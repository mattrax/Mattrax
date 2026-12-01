import { Data, Schema } from "effect";
import type {
  AppleReturnToServiceConfiguration,
  DdmDeclarationItem,
  DdmDeclarationItems,
  DdmTokens,
} from "@mattrax/management-backend";
import type { PlistValue } from "@mattrax/plist";

export { PlistParseError, PlistSerializeError } from "@mattrax/plist";

export class MdmError extends Data.TaggedError("MdmError")<{ message: string; cause?: unknown }> {}

export class DeviceNotFound extends Data.TaggedError("DeviceNotFound")<{ deviceId: string }> {}

// Effect's tagged-error payload is deliberately empty; \`Record<string, never>\`
// changes how it combines with sibling error unions.
// oxlint-disable-next-line typescript/no-empty-object-type -- Effect tagged error with no payload.
export class DeviceUnenrolled extends Data.TaggedError("DeviceUnenrolled")<{}> {}

export class DeclarationNotFound extends Data.TaggedError("DeclarationNotFound")<{
  declarationId: string;
}> {}

/**
 * A decoded plist dictionary.
 *
 * `PlistValue` also contains `Date`, `Uint8Array` and `ArrayBuffer`, which are
 * objects but cannot be indexed by key. Naming the guard keeps the plist
 * parsers honest instead of casting after a partial `typeof` check.
 */
export const isPlistObject = (value: unknown): value is { readonly [key: string]: PlistValue } =>
  typeof value === "object" &&
  value !== null &&
  !Array.isArray(value) &&
  !(value instanceof Date) &&
  !(value instanceof Uint8Array) &&
  !(value instanceof ArrayBuffer);

/**
 * Device and user identifiers Apple sends on every check-in.
 *
 * A device enrollment reports `UDID`; an Apple User Enrollment (BYOD) reports
 * the per-enrollment `EnrollmentID` instead. The user channel adds a user
 * identifier, which is `UserID` on macOS and Shared iPad and
 * `EnrollmentUserID` for a user enrollment on the user channel.
 */
const CheckinIdentifierFields = {
  UDID: Schema.optional(Schema.String),
  EnrollmentID: Schema.optional(Schema.String),
};

const UserChannelIdentifierFields = {
  UserID: Schema.optional(Schema.String),
  EnrollmentUserID: Schema.optional(Schema.String),
  UserShortName: Schema.optional(Schema.String),
  UserLongName: Schema.optional(Schema.String),
};

export const AuthenticatePlist = Schema.Struct({
  MessageType: Schema.Literal("Authenticate"),
  Topic: Schema.String,
  ...CheckinIdentifierFields,
  SerialNumber: Schema.optional(Schema.String),
  OSVersion: Schema.optional(Schema.String),
  Model: Schema.optional(Schema.String),
  ModelName: Schema.optional(Schema.String),
  ProductName: Schema.optional(Schema.String),
  /**
   * Apple Watch pairing token. Apple documents it inside `MachineInfo`; some
   * watchOS builds put the key at the top level of the Authenticate body, so
   * both shapes are accepted.
   */
  PAIRING_TOKEN: Schema.optional(Schema.Union([Schema.String, Schema.Uint8Array])),
  MachineInfo: Schema.optional(
    Schema.Struct({
      PAIRING_TOKEN: Schema.optional(Schema.Union([Schema.String, Schema.Uint8Array])),
      PRODUCT: Schema.optional(Schema.String),
      OS_VERSION: Schema.optional(Schema.String),
      SERIAL: Schema.optional(Schema.String),
    }),
  ),
});

export type AuthenticatePlist = typeof AuthenticatePlist.Type;

/** Apple Watch model identifiers (for example `Watch6,1`). */
export const isAppleWatchModel = (model: string | null | undefined): boolean =>
  /^Watch\d+,\d+$/i.test(model?.trim() ?? "");

/**
 * The watch pairing token from either shape Apple sends, and the model the
 * request names. A watch is rejected before the backend unless the token is
 * valid; an iPhone is unaffected.
 */
export const appleWatchAuthenticate = (auth: AuthenticatePlist) => {
  const model = auth.Model ?? auth.ModelName ?? auth.ProductName ?? auth.MachineInfo?.PRODUCT;
  const rawToken = auth.PAIRING_TOKEN ?? auth.MachineInfo?.PAIRING_TOKEN;
  const pairingToken =
    typeof rawToken === "string"
      ? rawToken.trim()
      : rawToken instanceof Uint8Array
        ? new TextDecoder().decode(rawToken).trim()
        : undefined;

  return {
    isWatch: isAppleWatchModel(model),
    model,
    pairingToken: pairingToken || undefined,
  };
};

export const TokenUpdatePlist = Schema.Struct({
  MessageType: Schema.Literal("TokenUpdate"),
  Topic: Schema.String,
  ...CheckinIdentifierFields,
  ...UserChannelIdentifierFields,
  PushMagic: Schema.String,
  Token: Schema.String,
  UnlockToken: Schema.optional(Schema.String),
  NotOnConsole: Schema.optional(Schema.Boolean),
  AwaitingConfiguration: Schema.optional(Schema.Boolean),
});

export type TokenUpdatePlist = typeof TokenUpdatePlist.Type;

export const CheckOutPlist = Schema.Struct({
  MessageType: Schema.Literal("CheckOut"),
  Topic: Schema.String,
  ...CheckinIdentifierFields,
  ...UserChannelIdentifierFields,
});

export type CheckOutPlist = typeof CheckOutPlist.Type;

/**
 * `UserAuthenticate` is the two-transaction handshake macOS uses before a
 * user-channel session. The first request carries a user identifier and no
 * `DigestResponse`; a second request carries the digest a client computed from
 * a challenge the server returned. User Enrollment sends
 * `EnrollmentUserID` instead of `UserID`, so neither may be required here.
 */
export const UserAuthenticatePlist = Schema.Struct({
  MessageType: Schema.Literal("UserAuthenticate"),
  ...UserChannelIdentifierFields,
  ...CheckinIdentifierFields,
  DigestResponse: Schema.optional(Schema.String),
});

export type UserAuthenticatePlist = typeof UserAuthenticatePlist.Type;

/**
 * `GetToken` asks the server for a token service credential (a Managed Apple
 * Account access token or an Apple Watch pairing token). It is unrelated to
 * the user channel's `AuthToken`.
 */
export const GetTokenPlist = Schema.Struct({
  MessageType: Schema.Literal("GetToken"),
  TokenServiceType: Schema.String,
  TokenParameters: Schema.optional(
    Schema.Struct({
      SecurityToken: Schema.optional(Schema.String),
      PhoneUDID: Schema.optional(Schema.String),
      WatchUDID: Schema.optional(Schema.String),
    }),
  ),
  ...CheckinIdentifierFields,
  ...UserChannelIdentifierFields,
});

export type GetTokenPlist = typeof GetTokenPlist.Type;

/**
 * A command result. Apple puts some answers under `QueryResponses` and others
 * (`UserList`, `DeviceLocation`) at the top level, so unknown keys must survive
 * decoding instead of being stripped before the management backend sees them.
 */
export const CommandResultPlist = Schema.StructWithRest(
  Schema.Struct({
    ...CheckinIdentifierFields,
    ...UserChannelIdentifierFields,
    Status: Schema.String,
    CommandUUID: Schema.optional(Schema.String),
    Command: Schema.optional(
      Schema.Struct({
        RequestType: Schema.String,
      }),
    ),
    QueryResponses: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
    ErrorChain: Schema.optional(
      Schema.Array(
        Schema.Struct({
          ErrorCode: Schema.Number,
          ErrorDomain: Schema.optional(Schema.String),
          localizedDescription: Schema.optional(Schema.String),
        }),
      ),
    ),
  }),
  [Schema.Record(Schema.String, Schema.Unknown)],
);

export type CommandResultPlist = typeof CommandResultPlist.Type;

export const SetBootstrapTokenPlist = Schema.Struct({
  MessageType: Schema.Literal("SetBootstrapToken"),
  // User Enrollment and newer flows identify the device by EnrollmentID.
  UDID: Schema.optional(Schema.String),
  BootstrapToken: Schema.optional(Schema.String),
  EnrollmentID: Schema.optional(Schema.String),
});

export const GetBootstrapTokenPlist = Schema.Struct({
  MessageType: Schema.Literal("GetBootstrapToken"),
  UDID: Schema.optional(Schema.String),
  EnrollmentID: Schema.optional(Schema.String),
});

/**
 * The device asks for the Return to Service configuration before erasing.
 * Apple sends this only for ADE devices whose cloud configuration enables
 * return to service (`is_return_to_service`).
 */
export const ReturnToServicePlist = Schema.Struct({
  MessageType: Schema.Literal("ReturnToService"),
  UDID: Schema.optional(Schema.String),
  EnrollmentID: Schema.optional(Schema.String),
});

export type ReturnToServicePlist = typeof ReturnToServicePlist.Type;

export const DDMStatusReport = Schema.Struct({
  /** Flat map of Apple status item paths to their values. */
  StatusItems: Schema.optional(Schema.Record(Schema.String, Schema.Unknown)),
  Errors: Schema.optional(
    Schema.Array(
      Schema.Struct({
        StatusItem: Schema.optional(Schema.String),
        Reasons: Schema.optional(
          Schema.Array(
            Schema.Struct({
              Code: Schema.optional(Schema.String),
              Description: Schema.optional(Schema.String),
              Details: Schema.optional(Schema.Unknown),
            }),
          ),
        ),
      }),
    ),
  ),
});

export type DDMStatusReport = typeof DDMStatusReport.Type;

export type CheckinIdentifiers = {
  readonly UDID?: string;
  readonly EnrollmentID?: string;
  readonly UserID?: string;
  readonly EnrollmentUserID?: string;
  readonly UserShortName?: string;
  readonly UserLongName?: string;
};

/**
 * Shared iPad never authenticates the person using it, so Apple sends this
 * sentinel as `UserID` on every user channel. It carries no per-user meaning;
 * the Managed Apple Account identifier in `UserShortName` is the real identity.
 */
export const SHARED_IPAD_USER_ID = "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF";

/** Which connection a check-in arrived on, and the identifiers that came with it. */
export type AppleCheckinChannel =
  | {
      readonly kind: "device";
      readonly deviceIdentifier: string;
      readonly enrollmentId?: string;
    }
  | {
      readonly kind: "user";
      readonly deviceIdentifier: string;
      readonly enrollmentId?: string;
      readonly userId: string;
      /**
       * `user-channel` is the macOS/Shared iPad user channel (`UserID`).
       * `user-enrollment` is Apple User Enrollment on the user channel
       * (`EnrollmentUserID`), where the enrollment itself is the user.
       */
      readonly source: "user-channel" | "user-enrollment";
      readonly userShortName?: string;
      readonly userLongName?: string;
    };

/**
 * Resolve the device and user identity from a check-in plist.
 *
 * Apple sends `UDID` for a device enrollment and `EnrollmentID` for an Apple
 * User Enrollment (BYOD). The user channel is identified by `UserID` on macOS,
 * `EnrollmentUserID` on a user-enrollment user channel, and the Managed Apple
 * Account identifier on Shared iPad.
 *
 * Shared iPad is the exception: Apple sends the same sentinel `UserID` for
 * every login because it never authenticates the user, so keying the channel on
 * it would merge every person on the device into one row. `UserShortName`
 * carries the Managed Apple Account identifier and is required there, so it
 * becomes the key.
 */
export const resolveCheckinChannel = (
  identifiers: CheckinIdentifiers,
): AppleCheckinChannel | null => {
  const deviceIdentifier = identifiers.UDID ?? identifiers.EnrollmentID;

  if (!deviceIdentifier) return null;

  const enrollmentId = identifiers.EnrollmentID;
  const rawUserId = identifiers.UserID ?? identifiers.EnrollmentUserID;

  if (!rawUserId) return { kind: "device", deviceIdentifier, enrollmentId };

  const sharedIpad = rawUserId === SHARED_IPAD_USER_ID;
  const userId = sharedIpad ? (identifiers.UserShortName ?? rawUserId) : rawUserId;

  return {
    kind: "user",
    deviceIdentifier,
    enrollmentId,
    userId,
    source: identifiers.EnrollmentUserID ? "user-enrollment" : "user-channel",
    userShortName: identifiers.UserShortName,
    userLongName: identifiers.UserLongName,
  };
};

/**
 * DDM and return-to-service wire shapes.
 *
 * These are derived from the canonical `@mattrax/management-backend` Schemas
 * rather than copied as plain objects. Every key map must name every canonical
 * field (or every field it sends), so adding or renaming a server-side field
 * fails the build here until the matching plist key is chosen. The exported
 * `…MatchesCanonical` aliases prove the decoding Schema and the mapped type are
 * the same shape, so neither copy can drift without a compile error.
 */

/**
 * Every canonical field must be mapped to a plist key.
 *
 * The `-?` is load-bearing: a homomorphic map would keep optional canonical
 * fields optional, so a key map could silently omit e.g. `wifiProfileData` and
 * the exported Schema would keep the field while nothing ever populated it.
 * Required mapped keys make that a compile error.
 */
export type WireKeys<Source> = { readonly [K in keyof Source]-?: string };

/** The subset of canonical fields a particular wire shape sends. */
type SelectedWireKeys<Source> = { readonly [K in keyof Source]?: string };

type Mapped<Source, Keys extends SelectedWireKeys<Source>> = {
  readonly [K in keyof Source as K extends keyof Keys ? Keys[K] & string : never]: Source[K];
};

type SameShape<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;

type Assert<T extends true> = T;

/**
 * Rename canonical fields onto their plist keys.
 *
 * Unset optional fields are omitted instead of serialised, which is the shape
 * Apple expects: a disabled Return to Service must not carry an empty
 * `WiFiProfileData` or `BootstrapToken`.
 */
const mapKeys = <Source extends object, const Keys extends SelectedWireKeys<Source>>(
  source: Source,
  keys: Keys,
): Mapped<Source, Keys> =>
  Object.fromEntries(
    (Object.keys(keys) as Array<keyof Source>)
      .filter((sourceKey) => source[sourceKey] !== undefined)
      .map((sourceKey) => [keys[sourceKey], source[sourceKey]]),
  ) as Mapped<Source, Keys>;

const ddmDeclarationItemKeys = {
  identifier: "Identifier",
  serverToken: "ServerToken",
} as const satisfies WireKeys<DdmDeclarationItem>;

export type DdmDeclarationItemResponse = Mapped<DdmDeclarationItem, typeof ddmDeclarationItemKeys>;

export const DdmDeclarationItemResponse = Schema.Struct({
  Identifier: Schema.String,
  ServerToken: Schema.String,
});

/** Compile-time proof that the Schema above still decodes the mapped shape. */
export type DdmDeclarationItemResponseMatchesCanonical = Assert<
  SameShape<typeof DdmDeclarationItemResponse.Type, DdmDeclarationItemResponse>
>;

const ddmDeclarationItemsKeys = {
  activations: "Activations",
  configurations: "Configurations",
  assets: "Assets",
  management: "Management",
} as const satisfies WireKeys<DdmDeclarationItems>;

/**
 * Every canonical category is a list of declaration items. The conditional
 * makes a category that stops being one a compile error instead of a wire shape
 * that silently omits the new payload.
 */
type DdmDeclarationCategories = {
  readonly [
    K in keyof DdmDeclarationItems
  ]: DdmDeclarationItems[K] extends ReadonlyArray<DdmDeclarationItem>
    ? ReadonlyArray<DdmDeclarationItemResponse>
    : never;
};

export type DdmDeclarationItemsResponse = {
  readonly Declarations: Mapped<DdmDeclarationCategories, typeof ddmDeclarationItemsKeys>;
  readonly DeclarationsToken: string;
};

export const DdmDeclarationItemsResponse = Schema.Struct({
  Declarations: Schema.Struct({
    Activations: Schema.Array(DdmDeclarationItemResponse),
    Configurations: Schema.Array(DdmDeclarationItemResponse),
    Assets: Schema.Array(DdmDeclarationItemResponse),
    Management: Schema.Array(DdmDeclarationItemResponse),
  }),
  DeclarationsToken: Schema.String,
});

/** Compile-time proof that the Schema above still decodes the mapped shape. */
export type DdmDeclarationItemsResponseMatchesCanonical = Assert<
  SameShape<typeof DdmDeclarationItemsResponse.Type, DdmDeclarationItemsResponse>
>;

// The per-type tokens are backend bookkeeping; only the combined declarations
// token crosses to the device. `satisfies` forces new canonical fields to be
// classified here instead of being dropped silently.
const ddmTokensKeys = {
  declarationsToken: "DeclarationsToken",
} as const satisfies WireKeys<
  Omit<DdmTokens, "activationsToken" | "configurationsToken" | "assetsToken" | "managementToken">
>;

export type DdmTokensResponse = {
  readonly SyncTokens: Mapped<Pick<DdmTokens, keyof typeof ddmTokensKeys>, typeof ddmTokensKeys> & {
    /** Generated per response; this is not a canonical backend field. */
    readonly Timestamp: string;
  };
};

export const DdmTokensResponse = Schema.Struct({
  SyncTokens: Schema.Struct({
    DeclarationsToken: Schema.String,
    Timestamp: Schema.String,
  }),
});

/** Compile-time proof that the Schema above still decodes the mapped shape. */
export type DdmTokensResponseMatchesCanonical = Assert<
  SameShape<typeof DdmTokensResponse.Type, DdmTokensResponse>
>;

const returnToServiceKeys = {
  enabled: "Enabled",
  wifiProfileData: "WiFiProfileData",
  bootstrapToken: "BootstrapToken",
} as const satisfies WireKeys<Omit<AppleReturnToServiceConfiguration, "reason">>;

/**
 * `reason` is diagnostics only and deliberately absent: it must never reach the
 * device.
 */
export type AppleReturnToServiceResponse = Mapped<
  Pick<AppleReturnToServiceConfiguration, keyof typeof returnToServiceKeys>,
  typeof returnToServiceKeys
>;

export const AppleReturnToServiceResponse = Schema.Struct({
  Enabled: Schema.Boolean,
  WiFiProfileData: Schema.optional(Schema.Uint8Array),
  BootstrapToken: Schema.optional(Schema.Uint8Array),
});

/** Compile-time proof that the Schema above still decodes the mapped shape. */
export type AppleReturnToServiceResponseMatchesCanonical = Assert<
  SameShape<typeof AppleReturnToServiceResponse.Type, AppleReturnToServiceResponse>
>;

/** Build the `tokens` endpoint response from the canonical backend tokens. */
export const ddmTokensResponse = (
  tokens: Pick<DdmTokens, "declarationsToken">,
  timestamp: string,
): DdmTokensResponse => ({
  SyncTokens: {
    ...mapKeys(tokens, ddmTokensKeys),
    Timestamp: timestamp,
  },
});

/** Build the `declaration-items` endpoint response from the canonical items. */
export const ddmDeclarationItemsResponse = (
  items: DdmDeclarationItems,
  declarationsToken: string,
): DdmDeclarationItemsResponse => {
  const toResponse = (item: DdmDeclarationItem): DdmDeclarationItemResponse =>
    mapKeys(item, ddmDeclarationItemKeys);

  return {
    Declarations: {
      Activations: items.activations.map(toResponse),
      Configurations: items.configurations.map(toResponse),
      Assets: items.assets.map(toResponse),
      Management: items.management.map(toResponse),
    },
    DeclarationsToken: declarationsToken,
  };
};

/** Build the device-facing Return to Service plist body. */
export const appleReturnToServiceResponse = (
  configuration: AppleReturnToServiceConfiguration,
): AppleReturnToServiceResponse => {
  if (!configuration.enabled) return { Enabled: false };

  return mapKeys(configuration, returnToServiceKeys);
};
